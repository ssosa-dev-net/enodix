//! Back up on login: each SSH session to a host whose `backup_on_login`
//! setting is on saves the host's configuration once connected, so that
//! the state before the user's changes is always in the history.
//!
//! The backup is a [`WhenConnected`] given to the session when it is opened
//! ([`crate::session::OpenOptions::when_connected`]). Each time the session
//! connects (reconnects included), it runs the config-backup step of a job
//! ([`super::JobStep::ConfigBackup`]: privileged mode, no paging, the
//! show-config command) on a second shell channel on the session's own
//! connection: no second login, and nothing in the terminal. If the device
//! refuses a second channel and the session logged in with a stored
//! credential profile, a second, headless connection with that profile is
//! used instead (asking nothing, as a job); a typed or prompted login gives
//! up, as a second connection would have to ask for it again. The outcome
//! reaches the session's owner as [`SessionEvent::Backup`]; the terminal
//! never waits for it.
//!
//! The setting is the workspace's, and so may be the platform definition
//! whose commands it sends (#89): a backup on login runs only once the
//! user has approved it for that host on this computer, and the
//! definition with it if the definition comes from the workspace (see
//! [`crate::approvals`]). Until then, each time the session connects it
//! asks first ([`LoginBackupOutcome::Asking`], answered with
//! [`LoginBackupGate::decide_question`]), showing what it would send, and sends
//! nothing before the answer. Once it runs, it says so
//! ([`LoginBackupOutcome::Started`]) before sending anything. How it ended is
//! in the record of the log folder ([`LoginBackupGate::with_record`]).
//!
//! [`SessionEvent::Backup`]: crate::session::SessionEvent::Backup

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::run::Allowed;
use super::{given, BackupWork, EnableSecret, HostWork, PlannedHost, DEFAULT_COMMAND_TIMEOUT};
use crate::approvals::{Approvals, LoginBackupKey};
use crate::configs::{ConfigStore, GitOutcome, SaveOutcome, Shrunk};
use crate::credentials::{HostLogin, Profiles};
use crate::logging::{ActionRecord, Device, Entry, JobResult};
use crate::platform::PlatformInUse;
use crate::session::{
    login_needing_person, ConnectedSession, Passphrases, QuestionId, SessionId, SshTarget,
    WhenConnected,
};
use crate::workspace::{HostId, Protocol, Workspace};

/// How often a backup waiting for its question's answer looks whether its
/// connection is still there.
const ANSWER_CHECK: Duration = Duration::from_millis(250);

/// How a session to a host logged in, which decides whether a device that
/// refuses a second channel gets a second connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLogin {
    /// With the host's stored credential profile: a second connection can
    /// log in with it too, asking nothing.
    Profile,
    /// With a login the user typed or was asked for: a second connection
    /// would have to ask again, so there is none.
    Typed,
}

/// Where a backup on login stands, and how it ended. Each connection
/// reports, in order: perhaps [`Self::Asking`] (then perhaps
/// [`Self::Declined`], which ends it), then [`Self::Started`], then one
/// of the three ends below it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LoginBackupOutcome {
    /// Not approved yet: nothing is sent until the user answers
    /// `question` ([`LoginBackupGate::decide_question`]).
    Asking { question: Box<LoginBackupQuestion> },
    /// The user said not now: nothing was sent. The next connection asks
    /// again.
    Declined,
    /// The user said always, but the answer could not be kept on this
    /// computer, for `reason` (the approvals file cannot be read or
    /// written): the backup runs this once, and the next connection asks
    /// again. Comes before [`Self::Started`].
    NotKept { reason: String },
    /// Approved: the backup is running, out of sight, on a second channel
    /// (or connection).
    Started,
    /// The configuration changed (or is the host's first): kept as
    /// `version`.
    Saved {
        version: String,
        /// Set when it is far smaller than the version before it (#512).
        #[serde(skip_serializing_if = "Option::is_none")]
        shrunk: Option<Shrunk>,
    },
    /// The configuration is the same as the latest version, `version`.
    Unchanged { version: String },
    /// No configuration was kept, for `reason`.
    Failed { reason: String },
    /// Sent after `Saved` or `Unchanged` when a git repository is named
    /// (#163): what writing the configuration there did.
    GitStore { outcome: GitOutcome },
}

impl From<SaveOutcome> for LoginBackupOutcome {
    fn from(outcome: SaveOutcome) -> Self {
        match outcome {
            SaveOutcome::Saved { version, shrunk } => Self::Saved { version, shrunk },
            SaveOutcome::Unchanged { version } => Self::Unchanged { version },
        }
    }
}

/// What a backup on login asks before it first runs for a host: what it
/// would send, out of sight, and what drives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginBackupQuestion {
    /// What [`LoginBackupGate::decide_question`] answers it by.
    pub id: QuestionId,
    /// The host's name, as the workspace names it.
    pub name: String,
    /// The lines it sends, in order: the privilege command, the
    /// disable-paging command, the show-config command (those the
    /// definition has).
    pub commands: Vec<String>,
    /// The credential profile whose enable secret is typed when the
    /// device answers the privilege command with the definition's
    /// privilege prompt; `None` when none would be.
    pub enable_secret_of: Option<String>,
    /// The definition that drives it, with every pattern, where it comes
    /// from and its digest.
    pub platform: PlatformInUse,
    /// Whether that definition may already be used (built in, or approved
    /// as it is now): when not, answering [`LoginBackupDecision::Always`]
    /// approves it too.
    pub platform_approved: bool,
}

/// The user's answer to a [`LoginBackupQuestion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LoginBackupDecision {
    /// Send nothing this time; ask again at the next connection. What
    /// closing the session means too.
    NotNow,
    /// Back up now and at every login to this host from now on, with this
    /// definition (approved too, if it comes from the workspace); kept in
    /// the data folder. A changed definition asks again.
    Always,
}

/// Where backups on login read the user's approvals and wait for their
/// questions' answers. Cloning gives another handle to the same one; the
/// app keeps one for all its sessions.
#[derive(Clone, Default)]
pub struct LoginBackupGate {
    approvals: Approvals,
    /// Where the backups are recorded (#616).
    record: ActionRecord,
    waiting: Arc<Mutex<Waiting>>,
    /// The logins of every backup planned through it that is still
    /// around, for [`Self::forget_logins`].
    held: Arc<Mutex<Vec<Weak<Mutex<Secrets>>>>>,
}

/// The logins a backup on login runs with, shared by its clones (the
/// session's, its connection's, a running backup's) so that a lock wipes
/// them all at once (#96).
#[derive(Default)]
struct Secrets {
    /// The profile target for a second connection.
    target: Option<SshTarget>,
    enable_secret: Option<EnableSecret>,
    /// Dropped for a lock: the backup does not run any more.
    forgotten: bool,
}

/// Why a backup on login did not run after the vault was locked (#96).
pub const BACKUP_VAULT_LOCKED: &str =
    "the vault is locked, and the backup's login with it: it did not run; unlock the vault and reconnect to back up";

/// [`LoginBackupGate::decide_question`] for a session whose backup asks nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the backup on login of this session is not asking anything")]
pub struct NotAsking;

/// The question each session's backup waits with.
type Waiting = HashMap<SessionId, (QuestionId, oneshot::Sender<LoginBackupDecision>)>;

impl LoginBackupGate {
    /// A gate over `approvals`.
    pub fn new(approvals: Approvals) -> Self {
        Self {
            approvals,
            record: ActionRecord::default(),
            waiting: Arc::default(),
            held: Arc::default(),
        }
    }

    /// The same, each backup planned through it told to `record` (#616).
    #[must_use]
    pub fn with_record(mut self, record: ActionRecord) -> Self {
        self.record = record;
        self
    }

    /// Drops what every backup planned through it holds (#96: the vault
    /// was locked): their logins are wiped, a question still waiting goes
    /// unanswered, and none of them runs from then on
    /// ([`BACKUP_VAULT_LOCKED`]).
    pub fn forget_logins(&self) {
        self.lock().clear();
        let held: Vec<_> =
            std::mem::take(&mut *self.held.lock().unwrap_or_else(PoisonError::into_inner));
        for secrets in held.iter().filter_map(Weak::upgrade) {
            let mut secrets = secrets.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(mut target) = secrets.target.take() {
                target.wipe();
            }
            secrets.enable_secret = None;
            secrets.forgotten = true;
        }
    }

    /// Keeps `secrets` for [`Self::forget_logins`].
    fn hold(&self, secrets: &Arc<Mutex<Secrets>>) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.retain(|kept| kept.strong_count() > 0);
        held.push(Arc::downgrade(secrets));
    }

    /// The approvals it reads.
    pub fn approvals(&self) -> &Approvals {
        &self.approvals
    }

    /// Answers `question`, which the backup on login of session `session`
    /// asks ([`LoginBackupOutcome::Asking`]) and the user was shown: dropped
    /// if another one waits by then (the session connected again, and the
    /// definition may be another).
    pub fn decide_question(
        &self,
        session: SessionId,
        question: QuestionId,
        decision: LoginBackupDecision,
    ) -> Result<(), NotAsking> {
        let mut waiting = self.lock();
        if waiting.get(&session).is_none_or(|(id, _)| *id != question) {
            return Err(NotAsking);
        }
        let (_, answer) = waiting.remove(&session).ok_or(NotAsking)?;
        answer.send(decision).map_err(|_| NotAsking)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The backup on login of one host, ready to give a session.
#[derive(Clone)]
pub struct LoginBackup {
    host: PlannedHost,
    store: ConfigStore,
    /// The workspace id the history is kept under.
    workspace: String,
    command_timeout: Duration,
    /// The definition that drives it.
    platform: PlatformInUse,
    /// What its approval covers.
    key: LoginBackupKey,
    gate: LoginBackupGate,
    /// Its logins, out of `host`'s work until it runs.
    secrets: Arc<Mutex<Secrets>>,
}

impl std::fmt::Debug for LoginBackup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginBackup")
            .field("host", &self.host.id)
            .field("platform", &self.platform.definition.name)
            .finish_non_exhaustive()
    }
}

impl LoginBackup {
    /// The backup a session to the host `id`, logged in as `login`, makes
    /// once connected, keeping configurations in `store`; `None` when none
    /// applies: the host's `backup_on_login` is off, it is not in the
    /// workspace, its protocol is not SSH, no usable platform definition
    /// with a show-config command applies to it, or the workspace has no
    /// id. The enable secret of the host's stored profile (if any) answers
    /// the privilege command's question, whatever the login. It runs only
    /// as `gate`'s approvals allow, asking otherwise (see the module).
    pub fn plan(
        workspace: &Workspace,
        profiles: &Profiles<'_>,
        id: &HostId,
        login: SessionLogin,
        store: ConfigStore,
        gate: &LoginBackupGate,
    ) -> Option<Self> {
        let host = workspace.resolve_host(id)?;
        if !host.settings.backup_on_login.value || host.settings.protocol.value != Protocol::Ssh {
            return None;
        }
        let listed = workspace.host_platform_listed(id)?;
        let definition = &listed.definition;
        let platform = PlatformInUse::from(listed);
        let command = given(&definition.show_config)?;
        let workspace_id = workspace.id()?.to_string();
        let profile = match profiles.login_with(id, Protocol::Ssh) {
            Ok(HostLogin::Profile { profile, .. }) => Some(profile),
            _ => None,
        };
        let enable_secret = profile
            .as_deref()
            .and_then(|profile| EnableSecret::of(profiles, profile).ok().flatten());
        // A second connection asks nothing: none if the device's login
        // would. Whether a jump host's would is looked at when it runs: the
        // first session through one has just logged in to it (#125).
        let target = match login {
            SessionLogin::Profile => profiles.profile_target(id).ok().filter(|target| {
                login_needing_person(&target.auth, Passphrases::GivenHere).is_none()
            }),
            SessionLogin::Typed => None,
        };
        let secrets = Arc::new(Mutex::new(Secrets {
            target,
            enable_secret,
            forgotten: false,
        }));
        gate.hold(&secrets);
        let key = LoginBackupKey {
            workspace: workspace_id.clone(),
            host: id.to_string(),
            address: host.host.address.clone(),
            port: host.settings.port.as_ref().map_or(22, |port| port.value),
            profile: profile.clone(),
        };
        // Its logins stay in `secrets` until it runs.
        // Asked nothing, so no keys: the login has already been made.
        let mut work = HostWork::new(Vec::new());
        work.profile = profile;
        work.prompt = definition.prompt.clone();
        work.privilege_command = given(&definition.privilege_command);
        work.privilege_prompt = given(&definition.privilege_prompt);
        work.disable_paging = given(&definition.disable_paging);
        work.pace = super::Pace::of(definition);
        work.backup = Some(BackupWork::of(
            definition,
            command,
            super::retention_of(&host.settings),
        ));
        work.platform = Some(platform.clone());
        Some(Self {
            host: PlannedHost {
                id: id.clone(),
                name: host.host.name.clone(),
                address: host.host.address.clone(),
                protocol: Some(Protocol::Ssh),
                legacy_crypto: false,
                tls: false,
                serial_port: None,
                logout: None,
                environment: host.settings.environment.as_ref().map(|e| e.value),
                platform: definition.name.clone(),
                platform_in_use: Some(platform.clone()),
                platform_warning: None,
                on_error: None,
                timeouts: Some(super::HostTimeouts::resolve(
                    &work.pace,
                    &super::JobSettings::default(),
                )),
                destination: None,
                fetch_from: None,
                fetch_into: None,
                verification: None,
                space_reading: None,
                host_keys: None,
                lines: Vec::new(),
                differs: false,
                // It sends the show-config command only.
                guarded: Vec::new(),
                guard: crate::guard::CommandGuard::everywhere(),
                work,
            },
            store,
            workspace: workspace_id,
            command_timeout: DEFAULT_COMMAND_TIMEOUT,
            key,
            platform,
            gate: gate.clone(),
            secrets,
        })
    }

    /// The same backup, letting the device stay quiet for `timeout`
    /// (instead of [`DEFAULT_COMMAND_TIMEOUT`]) without its prompt after
    /// each line. As in a job, it counts from the last output, and output
    /// that goes on without the prompt ends at
    /// [`super::DEFAULT_COMMAND_LIMIT`].
    pub fn with_command_timeout(mut self, timeout: Duration) -> Self {
        self.command_timeout = timeout;
        self
    }

    /// The host it backs up.
    pub fn host(&self) -> &HostId {
        &self.host.id
    }

    /// What an approval of it covers: the host, where it is reached and
    /// the profile that applies, as planned.
    pub fn key(&self) -> &LoginBackupKey {
        &self.key
    }

    fn secrets(&self) -> std::sync::MutexGuard<'_, Secrets> {
        self.secrets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the vault was locked since `session` started connecting, or
    /// its logins were dropped (#96): then it does not run.
    fn locked(&self, session: &ConnectedSession) -> bool {
        self.secrets().forgotten || session.vault_locked_since_connecting()
    }

    /// Whether it may run without asking, as the approvals are now.
    fn approved(&self) -> bool {
        let approvals = self.gate.approvals();
        approvals.login_backup_approved(&self.key) && approvals.trusts(&self.platform)
    }

    /// What it asks before running.
    fn question(&self, id: QuestionId) -> LoginBackupQuestion {
        let work = &self.host.work;
        let show = work.backup.as_ref().map(|backup| backup.command.clone());
        let commands = [&work.privilege_command, &work.disable_paging, &show]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        let has_enable_secret = self.secrets().enable_secret.is_some();
        let enable_secret_of = work
            .profile
            .clone()
            .filter(|_| has_enable_secret)
            .filter(|_| work.privilege_command.is_some() && work.privilege_prompt.is_some());
        LoginBackupQuestion {
            id,
            name: self.host.name.clone(),
            commands,
            enable_secret_of,
            platform: self.platform.clone(),
            platform_approved: self.gate.approvals().trusts(&self.platform),
        }
    }

    /// Asks `session`'s owner whether to run, and waits for the answer;
    /// `None` when the connection ended, or connected again (which asks
    /// again), first.
    async fn ask(&self, session: &ConnectedSession) -> Option<LoginBackupDecision> {
        let (answer, mut answered) = oneshot::channel();
        // A question of an earlier connection still waiting is dropped
        // here: it ends unanswered.
        let id = QuestionId::next();
        self.gate.lock().insert(session.id(), (id, answer));
        session.report_backup(LoginBackupOutcome::Asking {
            question: Box::new(self.question(id)),
        });
        let mut check = tokio::time::interval(ANSWER_CHECK);
        loop {
            tokio::select! {
                decision = &mut answered => return decision.ok(),
                _ = check.tick() => {
                    if !session.manager().is_connected(session.id()) {
                        answered.close();
                        let decision = answered.try_recv().ok();
                        let mut waiting = self.gate.lock();
                        if waiting.get(&session.id()).is_some_and(|(_, w)| w.is_closed()) {
                            waiting.remove(&session.id());
                        }
                        return decision;
                    }
                }
            }
        }
    }

    /// Remembers that the user always backs up this host with this
    /// definition. A write that fails still runs this backup, and the next
    /// connection asks again: what went wrong then.
    fn approve(&self) -> Result<(), String> {
        let approvals = self.gate.approvals();
        let kept = if self.platform.source.from_workspace() {
            approvals.approve_platform(&self.platform.definition)
        } else {
            Ok(())
        };
        kept.and_then(|()| approvals.approve_login_backup(self.key.clone()))
            .map_err(|error| {
                format!(
                    "your answer could not be kept on this computer ({}: {error}), so the next connection asks again",
                    crate::approvals::FILE_NAME
                )
            })
    }
}

impl WhenConnected for LoginBackup {
    fn connected(&self, session: ConnectedSession) {
        let mut backup = self.clone();
        tokio::spawn(async move {
            let refused = |session: &ConnectedSession| {
                session.report_backup(LoginBackupOutcome::Failed {
                    reason: BACKUP_VAULT_LOCKED.into(),
                });
            };
            if backup.locked(&session) {
                return refused(&session);
            }
            let mut allowed = Allowed::LoginBackup(backup.key.clone());
            if !backup.approved() {
                let decision = backup.ask(&session).await;
                // A lock while it asked: whatever the answer, it does not
                // run.
                if backup.locked(&session) {
                    return refused(&session);
                }
                match decision {
                    Some(LoginBackupDecision::Always) => {
                        if let Err(reason) = backup.approve() {
                            let approvals = backup.gate.approvals();
                            approvals.login_backup_given_once(&backup.key);
                            session.report_backup(LoginBackupOutcome::NotKept { reason });
                            allowed = Allowed::ThisOnce;
                        }
                    }
                    Some(LoginBackupDecision::NotNow) => {
                        session.report_backup(LoginBackupOutcome::Declined);
                        return;
                    }
                    None => return,
                }
            }
            // Its logins go into the work only now, after the last check;
            // they are wiped with it when it ends.
            {
                let secrets = backup
                    .secrets
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if secrets.forgotten || session.vault_locked_since_connecting() {
                    drop(secrets);
                    return refused(&session);
                }
                backup.host.work.target = secrets.target.clone();
                backup.host.work.enable_secret = secrets.enable_secret.clone();
            }
            session.report_backup(LoginBackupOutcome::Started);
            let host_id = backup.host.id.clone();
            let masking = super::masking_of(&backup.host.work);
            let (store, workspace) = (backup.store.clone(), backup.workspace.clone());
            let approvals = backup.gate.approvals().clone();
            // The log folder of the moment it begins, as a job has: another
            // workspace may be open by its end.
            let (record, key) = (backup.gate.record.now(), backup.key.clone());
            let started = chrono::Local::now();
            let sent_digest = backup.host.sent_digest(false);
            let (result, opened) = super::run::back_up_on_login(
                session.manager(),
                backup.host,
                session.id(),
                (backup.store, backup.workspace),
                backup.command_timeout,
                session.logins_as_of(),
                (approvals, allowed),
            )
            .await;
            let ended = super::results::result_of(&result.state).unwrap_or(JobResult::Failed);
            if let Some(record) = record {
                record.keep([Entry::LoginBackup {
                    by: record.by(),
                    device: Device {
                        workspace: Some(key.workspace),
                        host: key.host,
                        address: key.address,
                        port: key.port,
                    },
                    result: ended,
                    started: started.to_rfc3339_opts(chrono::SecondsFormat::Millis, false),
                    sent_digest: sent_digest.filter(|_| opened && ended != JobResult::NotTried),
                }]);
            }
            let outcome = match (result.backup, result.state) {
                (Some(outcome), _) => outcome.into(),
                (None, super::HostState::Failed { reason }) => {
                    LoginBackupOutcome::Failed { reason }
                }
                (None, _) => LoginBackupOutcome::Failed {
                    reason: "the backup ended without keeping the configuration".into(),
                },
            };
            let kept = matches!(
                outcome,
                LoginBackupOutcome::Saved { .. } | LoginBackupOutcome::Unchanged { .. }
            );
            session.report_backup(outcome);
            if kept {
                let (store, workspace) = (store, workspace);
                let host = [(host_id, masking)];
                let git = tokio::task::spawn_blocking(move || {
                    store.commit_run_masking(&workspace, &host, "Back up on login")
                })
                .await;
                match git {
                    Ok(Some(outcome)) => {
                        session.report_backup(LoginBackupOutcome::GitStore { outcome });
                    }
                    Ok(None) => {}
                    Err(error) => session.report_backup(LoginBackupOutcome::GitStore {
                        outcome: GitOutcome::Failed {
                            reason: error.to_string(),
                        },
                    }),
                }
            }
        });
    }
}
