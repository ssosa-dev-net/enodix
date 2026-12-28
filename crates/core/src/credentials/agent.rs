//! The credential agent: the running app hands out credentials to the
//! headless binary (and through it, to scripts) the way an SSH agent hands
//! out signatures, so that a script needs no password written anywhere.
//!
//! [`AgentServer`] listens on the [`AgentEndpoint`] of a data folder (a
//! named pipe on Windows, a Unix socket elsewhere) that only the current
//! user can open, and answers from the store it is given (the app's
//! [`super::ActiveStore`]). [`AgentStore`] is the other end: a
//! [`CredentialStore`] that reads profiles and secrets over the pipe, so
//! that [`super::Profiles`] and [`super::Secrets`] (inheritance, jump
//! chains, names ignoring case) work over it unchanged. It only reads:
//! nothing can be stored or listed through the agent.
//!
//! The protocol is one JSON object per line each way, request then answer,
//! as many as the client likes on one connection. It is private to this
//! module: the app and the binary come from the same build.
//!
//! Only programs of the same user can connect, and what each is answered
//! is decided by [`AgentAccess`] (#95): a job's processes with the job's
//! token get that job's hosts' logins, any other program only the open
//! workspace's. Secrets travel only over the pipe and are wiped from the
//! buffers that carried them.

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
#[cfg(windows)]
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
#[cfg(windows)]
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroize;

use super::access::{
    peer, AgentAccess, AgentApproval, AgentRequestKind, AgentSessionUse, AgentToken, Asker,
    REFUSALS_BEFORE_DELAY, REFUSAL_DELAY,
};
use super::{
    CredentialProfile, CredentialStore, FailureReason, OneChange, ProfileAuth, SecretLookups,
    SecretPurpose, SecretValue, StoreContents, StoreError, VaultError, VaultStatus,
};
use crate::script_sessions::{
    GrantedSession, ScriptError, ScriptSessions, Sent, Shown, MAX_SEND_BYTES,
};
use crate::session::{app_folder, SessionId};
use crate::tunnel::{OpenTunnels, TunnelEvent};
use crate::workspace::{HostId, Workspace};

/// The longest request line the agent reads: names and scopes are short;
/// a script's send holds up to [`MAX_SEND_BYTES`] of text, each byte at
/// most six once written as JSON (`\u001b`), with room for the rest. A
/// longer line is answered that it is too long, and the connection ends
/// there (its rest is never read as another request).
const MAX_REQUEST: u64 = 256 * 1024;
const _: () = assert!(MAX_REQUEST as usize >= 6 * MAX_SEND_BYTES + 4096);
/// The most folders a request may name that no client is run from.
const MAX_FOLDERS: usize = 16;
/// The longest answer line a client reads: what a session showed
/// ([`crate::script_sessions::READ_LIMIT`]) with room for its escapes.
const MAX_ANSWER: u64 = 8 * 1024 * 1024;
/// How many tunnels' reports may wait to be written.
const TUNNEL_EVENTS: usize = 512;
/// The version of what the binary prints ([`HostCredentials`],
/// [`NamedSecret`]).
const OUTPUT_FORMAT: u32 = 1;
/// How long a client waits for a busy pipe (every instance in use) before
/// giving up.
#[cfg(windows)]
const BUSY_WAIT: Duration = Duration::from_secs(5);

/// The agent's socket in the data folder, outside Windows.
pub const AGENT_SOCKET: &str = "agent.sock";

/// Where the agent of one data folder listens: a named pipe on Windows
/// (named after the folder, so another data folder, as the smoke and the
/// tests use, has its own), a Unix socket in the folder elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEndpoint {
    path: PathBuf,
}

impl AgentEndpoint {
    /// The agent of the app that keeps its data in `data_folder`.
    pub fn for_data_folder(data_folder: &Path) -> Self {
        let folder = std::path::absolute(data_folder).unwrap_or_else(|_| data_folder.into());
        Self::at_folder(&folder)
    }

    #[cfg(windows)]
    fn at_folder(folder: &Path) -> Self {
        // One spelling per folder: components, ignoring case.
        let spelling: Vec<String> = folder
            .components()
            .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
            .collect();
        let digest = Sha256::digest(spelling.join("\\").as_bytes());
        let id = crate::logging::hex(&digest[..12]);
        Self {
            path: PathBuf::from(format!(r"\\.\pipe\enodix-agent-{id}")),
        }
    }

    #[cfg(not(windows))]
    fn at_folder(folder: &Path) -> Self {
        Self {
            path: folder.join(AGENT_SOCKET),
        }
    }

    /// The pipe's name or the socket's path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl fmt::Display for AgentEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.path.display().fmt(f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentError {
    /// Something else already listens there (another instance of the app).
    #[error("another program already serves credentials at {0}")]
    InUse(String),
    /// What serves there runs as another user: it is asked nothing.
    #[error("the program serving credentials at {0} runs as another user")]
    NotOurs(String),
    /// What is there was not left by an agent of this user (Unix: not a
    /// socket, or one others can open): it is asked nothing.
    #[error("the credential agent is not used: {0}")]
    NotAgent(String),
    #[error("the credential agent failed: {0}")]
    Io(String),
    /// The agent answered something this build does not understand.
    #[error("the credential agent answered something unexpected: {0}")]
    Protocol(String),
    /// The app refused a script's request for its live sessions (#161):
    /// why, as far as the asker may know.
    #[error("{0}")]
    Refused(String),
    /// What a script waited for in a live session did not show in time
    /// (#161).
    #[error("{0}")]
    TimedOut(String),
}

impl From<io::Error> for AgentError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
enum Request {
    Status,
    Profile {
        scope: String,
        name: String,
        /// A job's token ([`AgentToken`]), if the asker has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        /// The approval of the user's earlier yes ([`AgentApproval`]), if
        /// the asker holds one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<String>,
    },
    Secret {
        scope: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<String>,
    },
    /// A secret of a profile that a secret manager keeps (#177): the app
    /// reads the reference from its own store and asks the manager. Allowed
    /// as the profile is.
    Fetch {
        scope: String,
        name: String,
        what: SecretPurpose,
        /// The folders the asker's workspace controls, as full paths: the
        /// app runs no client from them either. An asker from before this
        /// sends none, and an app from before it does not read them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        folders: Vec<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<String>,
    },
    /// A script's live sessions (#161): always with the run's token.
    Session {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        call: SessionCall,
    },
    /// Tunnels to hosts of a running job behind jump hosts (#125): always
    /// with the run's token. The connection is theirs from then on: the
    /// agent writes an [`Answer::TunnelEvent`] for each thing that goes
    /// wrong, and they end with it.
    Tunnels {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        hosts: Vec<HostId>,
        /// The ports of each to tunnel besides its SSH port.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ports: Vec<u16>,
        /// To log in to those with legacy crypto on for the script
        /// (#667, [`crate::tunnel::plan_logging_in`]). An app from before it
        /// does not read it, and opens the tunnels it knows.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        legacy_login: bool,
    },
}

/// What a script asks of its live sessions (#161).
#[derive(Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum SessionCall {
    List,
    Ask {
        #[serde(default)]
        hosts: Vec<String>,
    },
    Send {
        session: u64,
        text: String,
        enter: bool,
    },
    Read {
        session: u64,
    },
    Expect {
        session: u64,
        pattern: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u64>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
enum Answer {
    Status {
        status: VaultStatus,
    },
    Profile {
        profile: Option<CredentialProfile>,
        /// The approval the user's yes to this request handed out, for
        /// the asker to show from now on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<String>,
    },
    Secret {
        value: Option<SecretValue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<String>,
    },
    /// A secret manager did not give the secret (#177).
    NotFetched {
        reason: FailureReason,
    },
    /// The store is a vault that is not unlocked.
    Locked {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<String>,
    },
    /// The asker may not have it ([`AgentAccess`]).
    Refused {
        message: String,
    },
    /// A script's sessions (#161).
    Sessions {
        sessions: Vec<GrantedSession>,
    },
    Sent {
        lines: usize,
    },
    Shown {
        text: String,
        #[serde(default)]
        dropped: bool,
    },
    /// A script's expect did not see its pattern in time.
    TimedOut {
        message: String,
    },
    /// The tunnels asked for (#125), as `enodix-cli tunnel` prints them
    /// ([`crate::tunnel::TunnelStatus`]).
    Tunnels {
        tunnels: serde_json::Value,
    },
    /// Something went wrong with them since.
    TunnelEvent {
        message: String,
    },
    Failed {
        message: String,
    },
}

impl Answer {
    /// Whether it hands a profile or a secret out.
    fn hands_out(&self) -> bool {
        matches!(
            self,
            Self::Profile {
                profile: Some(_),
                ..
            } | Self::Secret { value: Some(_), .. }
        )
    }

    /// The approval it hands out, if any.
    fn approval(&self) -> Option<&str> {
        match self {
            Self::Profile { approval, .. }
            | Self::Secret { approval, .. }
            | Self::Locked { approval } => approval.as_deref(),
            _ => None,
        }
    }

    fn wipe(&mut self) {
        match self {
            Self::Profile {
                profile: Some(profile),
                ..
            } => profile.wipe(),
            Self::Secret {
                value: Some(value), ..
            } => value.wipe(),
            Self::Tunnels { tunnels } => wipe_logins(tunnels),
            _ => {}
        }
    }
}

/// Wipes the passwords that a script's tunnels take (#667).
fn wipe_logins(tunnels: &mut serde_json::Value) {
    for tunnel in tunnels.as_array_mut().into_iter().flatten() {
        if let Some(serde_json::Value::String(password)) = tunnel.pointer_mut("/login/password") {
            password.zeroize();
        }
    }
}

/// What the agent answers `asker`'s `request` with, from `store`, as
/// `access` allows; `known` is what [`AgentAccess::jobs_known`] said of it.
fn answer(
    store: &dyn CredentialStore,
    access: &AgentAccess,
    asker: &Asker,
    known: bool,
    request: Request,
) -> Answer {
    let mut fetch = None;
    let (kind, scope, name, token, approval) = match request {
        Request::Status => {
            return Answer::Status {
                status: store.vault_status(),
            }
        }
        Request::Profile {
            scope,
            name,
            token,
            approval,
        } => (AgentRequestKind::Profile, scope, name, token, approval),
        Request::Secret {
            scope,
            name,
            token,
            approval,
        } => (AgentRequestKind::Secret, scope, name, token, approval),
        Request::Fetch {
            scope,
            name,
            what,
            folders,
            token,
            approval,
        } => {
            if folders.len() > MAX_FOLDERS || folders.iter().any(|folder| !folder.is_absolute()) {
                return Answer::Failed {
                    message: "the request names folders the app cannot check".into(),
                };
            }
            fetch = Some((what, folders));
            (AgentRequestKind::Profile, scope, name, token, approval)
        }
        Request::Session { .. } | Request::Tunnels { .. } => {
            return Answer::Failed {
                message: "this request is answered apart".into(),
            }
        }
    };
    let token = token.map(AgentToken::from_text);
    let approval = approval.map(AgentApproval::from_text);
    let verdict = match access.check(
        asker,
        known,
        token.as_ref(),
        approval.as_ref(),
        kind,
        &scope,
        &name,
    ) {
        Ok(verdict) => verdict,
        Err(message) => return Answer::Refused { message },
    };
    let given = verdict
        .approval
        .as_ref()
        .map(|approval| approval.as_str().to_string());
    let answer = if store.vault_status() == VaultStatus::Locked {
        Answer::Locked { approval: given }
    } else {
        let failed = |error: StoreError| Answer::Failed { message: error.0 };
        match kind {
            AgentRequestKind::Profile => match (store.get(&scope, &name), fetch) {
                (Ok(profile), Some((what, folders))) => {
                    let lookups = access.lookups_for(asker, &scope, &verdict);
                    let lookups = lookups.refusing_too(&folders);
                    fetched(profile.as_ref(), what, &scope, &lookups, given)
                }
                (Ok(profile), None) => Answer::Profile {
                    profile,
                    approval: given,
                },
                (Err(error), _) => failed(error),
            },
            AgentRequestKind::Secret => match store.get_secret(&scope, &name) {
                Ok(value) => Answer::Secret {
                    value,
                    approval: given,
                },
                Err(error) => failed(error),
            },
            // Asked with their own requests ([`answer_tunnels`],
            // [`answer_session`]).
            AgentRequestKind::Tunnel | AgentRequestKind::Session => {
                unreachable!("no store holds a tunnel or a session")
            }
        }
    };
    access.answered(asker, kind, &scope, &name, &verdict, answer.hands_out());
    answer
}

/// The secret `what` of `profile`, asked of its secret manager now (#177).
fn fetched(
    profile: Option<&CredentialProfile>,
    what: SecretPurpose,
    scope: &str,
    lookups: &SecretLookups,
    approval: Option<String>,
) -> Answer {
    let wanted = profile.and_then(|profile| match what {
        SecretPurpose::EnableSecret => profile.wanted_enable(scope),
        SecretPurpose::Password | SecretPurpose::Passphrase => profile.wanted_login(scope),
    });
    match wanted.map(|wanted| lookups.fetch_blocking(&wanted)) {
        Some(Ok(value)) => Answer::Secret {
            value: Some(value),
            approval,
        },
        Some(Err(failure)) => Answer::NotFetched {
            reason: failure.reason,
        },
        None => Answer::Secret {
            value: None,
            approval,
        },
    }
}

/// What the agent answers a script's `call` for its live sessions (#161),
/// asked with `token` by `asker`: only a process of a running job showing
/// that job's token is answered ([`AgentAccess::script_sessions`]). What it
/// is let into, what it does there and what it is refused go to the list of
/// what was asked (#484), never with what it sends or reads.
async fn answer_session(
    sessions: Option<&ScriptSessions>,
    access: &AgentAccess,
    asker: &Asker,
    token: Option<String>,
    call: SessionCall,
) -> Answer {
    let token = token.map(AgentToken::from_text);
    let session = match &call {
        SessionCall::List | SessionCall::Ask { .. } => None,
        SessionCall::Send { session, .. }
        | SessionCall::Read { session }
        | SessionCall::Expect { session, .. } => Some(SessionId(*session)),
    };
    let asked_hosts = match &call {
        SessionCall::Ask { hosts } => hosts.clone(),
        _ => Vec::new(),
    };
    // The hosts of the sessions it is about, looked up only for a refusal.
    let named = |root: Option<&Path>| match (sessions, session) {
        (Some(sessions), Some(session)) => sessions.host_of(session),
        (Some(sessions), None) => sessions.hosts_asked(&asked_hosts, root),
        (None, _) => Vec::new(),
    };
    let asked = match access.script_sessions(asker, token.as_ref(), named) {
        Ok(asked) => asked,
        Err(message) => return Answer::Refused { message },
    };
    let run = asked.run();
    let Some(sessions) = sessions else {
        let message = "this app offers no live sessions to scripts";
        asked.refused(None, &[], message.into());
        return Answer::Refused {
            message: message.into(),
        };
    };
    let refused = |error: ScriptError| {
        if let Some(why) = error.kept_reason() {
            asked.refused(session, &named(run.root()), why);
        }
        Answer::Refused {
            message: error.to_string(),
        }
    };
    let shown = |shown: crate::script_sessions::Shown| Answer::Shown {
        text: shown.text,
        dropped: shown.dropped,
    };
    match call {
        SessionCall::List => Answer::Sessions {
            sessions: sessions.list(run),
        },
        SessionCall::Ask { hosts } => match sessions
            .ask_noting(run, &hosts, |session| asked.let_in(session))
            .await
        {
            Ok(granted) => Answer::Sessions { sessions: granted },
            Err(error) => refused(error),
        },
        SessionCall::Send {
            session,
            mut text,
            enter,
        } => {
            let session = SessionId(session);
            let typed = || asked.uses(session, AgentSessionUse::Typed);
            let sent = sessions
                .send_noting(run, session, &text, enter, typed)
                .await;
            text.zeroize();
            match sent {
                Ok(sent) => Answer::Sent { lines: sent.lines },
                Err(error) => refused(error),
            }
        }
        SessionCall::Read { session } => match sessions.read(run, SessionId(session)).await {
            Ok(text) => {
                asked.uses(SessionId(session), AgentSessionUse::Read);
                shown(text)
            }
            Err(error) => refused(error),
        },
        SessionCall::Expect {
            session,
            pattern,
            timeout_ms,
        } => match sessions
            .expect_noting(
                run,
                SessionId(session),
                &pattern,
                timeout_ms.map(std::time::Duration::from_millis),
                || asked.uses(SessionId(session), AgentSessionUse::Read),
            )
            .await
        {
            Ok(text) => shown(text),
            Err(error @ ScriptError::TimedOut { .. }) => Answer::TimedOut {
                message: error.to_string(),
            },
            Err(error) => refused(error),
        },
    }
}

/// Opens the tunnels a script asks for (#125), as [`answer_session`] admits
/// it: the answer, and what keeps them open.
async fn answer_tunnels(
    access: &AgentAccess,
    asker: &Asker,
    token: Option<String>,
    hosts: Vec<HostId>,
    ports: Vec<u16>,
    legacy_login: bool,
    events: tokio::sync::mpsc::Sender<TunnelEvent>,
) -> (Answer, Option<OpenTunnels>) {
    let token = token.map(AgentToken::from_text);
    let (tunnels, asked) = match access.script_tunnels(asker, token.as_ref(), &hosts) {
        Ok(admitted) => admitted,
        Err(message) => return (Answer::Refused { message }, None),
    };
    // What nobody reads in time is dropped, never piled up.
    let report = move |event| drop(events.try_send(event));
    match tunnels.open(hosts, ports, legacy_login, report).await {
        Ok((status, open)) => {
            asked.opened(&tunnels, &status);
            let answer = Answer::Tunnels {
                tunnels: serde_json::to_value(status).unwrap_or_default(),
            };
            (answer, Some(open))
        }
        Err(message) => {
            asked.refused(&message);
            (Answer::Refused { message }, None)
        }
    }
}

/// Tells the other end what goes wrong with its tunnels, until it closes
/// the connection or they end.
async fn follow_tunnels(
    reader: &mut (impl AsyncRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    mut events: tokio::sync::mpsc::Receiver<TunnelEvent>,
) {
    let mut byte = [0u8; 1];
    loop {
        let event = tokio::select! {
            // It has nothing more to ask on this connection.
            _ = reader.read(&mut byte) => return,
            event = events.recv() => match event {
                Some(event) => event,
                None => return,
            },
        };
        let mut line = serde_json::to_vec(&Answer::TunnelEvent {
            message: event.to_string(),
        })
        .unwrap_or_default();
        line.push(b'\n');
        if writer.write_all(&line).await.is_err() || writer.flush().await.is_err() {
            return;
        }
    }
}

/// The running agent. Dropping it stops listening (connections being
/// answered end with it).
pub struct AgentServer {
    endpoint: AgentEndpoint,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for AgentServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentServer")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl AgentServer {
    /// Starts answering at `endpoint` from `store`, as `access` allows, on
    /// a thread of its own. Refused ([`AgentError::InUse`]) if something
    /// already listens there.
    pub fn start(
        endpoint: AgentEndpoint,
        store: Arc<dyn CredentialStore>,
        access: Arc<AgentAccess>,
    ) -> Result<Self, AgentError> {
        Self::start_serving(endpoint, store, access, None)
    }

    /// [`Self::start`], also offering scripts the app's live sessions
    /// (#161) through `sessions`: to a running job's processes showing its
    /// token, and only those the user grants.
    pub fn start_with_sessions(
        endpoint: AgentEndpoint,
        store: Arc<dyn CredentialStore>,
        access: Arc<AgentAccess>,
        sessions: ScriptSessions,
    ) -> Result<Self, AgentError> {
        Self::start_serving(endpoint, store, access, Some(sessions))
    }

    fn start_serving(
        endpoint: AgentEndpoint,
        store: Arc<dyn CredentialStore>,
        access: Arc<AgentAccess>,
        sessions: Option<ScriptSessions>,
    ) -> Result<Self, AgentError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let listener = {
            let _entered = runtime.enter();
            listener::Listener::bind(&endpoint)?
        };
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let thread = std::thread::Builder::new()
            .name("credential agent".into())
            .spawn(move || runtime.block_on(listener.serve(store, access, sessions, stopped)))?;
        Ok(Self {
            endpoint,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    pub fn endpoint(&self) -> &AgentEndpoint {
        &self.endpoint
    }
}

impl Drop for AgentServer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Answers the requests of one connection (from `asker`) until it closes.
async fn serve_connection<S: AsyncRead + AsyncWrite>(
    stream: S,
    store: Arc<dyn CredentialStore>,
    access: Arc<AgentAccess>,
    sessions: Option<ScriptSessions>,
    asker: Arc<Asker>,
) {
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = tokio::io::BufReader::new(reader);
    let mut refusals: u32 = 0;
    loop {
        let mut line = Vec::new();
        match (&mut reader)
            .take(MAX_REQUEST)
            .read_until(b'\n', &mut line)
            .await
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let too_long = !line.ends_with(b"\n");
        let request = serde_json::from_slice::<Request>(&line);
        // A script's line may be a secret it types.
        line.zeroize();
        // It may come from a job whose processes are not known yet (#486):
        // whatever it asks for, it is decided on once they are.
        let known = match &request {
            Ok(request) if !too_long && !matches!(request, Request::Status) => {
                access.jobs_known(&asker).await
            }
            _ => true,
        };
        if let (false, Ok(Request::Tunnels { .. })) = (too_long, &request) {
            let Ok(Request::Tunnels {
                token,
                hosts,
                ports,
                legacy_login,
            }) = request
            else {
                return;
            };
            let (events, reports) = tokio::sync::mpsc::channel(TUNNEL_EVENTS);
            let mut byte = [0u8; 1];
            let answering =
                answer_tunnels(&access, &asker, token, hosts, ports, legacy_login, events);
            let (mut answer, _open) = tokio::select! {
                answered = answering => answered,
                // It went away while they were being opened.
                _ = reader.read(&mut byte) => return,
            };
            let mut text = serde_json::to_vec(&answer).unwrap_or_default();
            text.push(b'\n');
            answer.wipe();
            let written = writer.write_all(&text).await.is_ok() && writer.flush().await.is_ok();
            text.zeroize();
            if written {
                follow_tunnels(&mut reader, &mut writer, reports).await;
            }
            return;
        }
        let mut answer = match request {
            _ if too_long => Answer::Failed {
                message: "the request is too long".into(),
            },
            // A script's sessions (#161): its own tasks, never the store's
            // threads; an expect may wait a while.
            Ok(Request::Session { token, call }) => {
                answer_session(sessions.as_ref(), &access, &asker, token, call).await
            }
            // The store may be slow (the keychain, a vault being unlocked):
            // other connections go on meanwhile.
            Ok(request) => {
                let store = store.clone();
                let access = access.clone();
                let asker = asker.clone();
                tokio::task::spawn_blocking(move || {
                    answer(store.as_ref(), &access, &asker, known, request)
                })
                .await
                .unwrap_or_else(|error| Answer::Failed {
                    message: error.to_string(),
                })
            }
            Err(error) => Answer::Failed {
                message: format!("the request is not understood: {error}"),
            },
        };
        // A connection that keeps getting nothing (refusals, names that are
        // not there) is slowed down (#95).
        if matches!(
            answer,
            Answer::Refused { .. }
                | Answer::Profile { profile: None, .. }
                | Answer::Secret { value: None, .. }
        ) {
            refusals = refusals.saturating_add(1);
            if refusals > REFUSALS_BEFORE_DELAY {
                tokio::time::sleep(REFUSAL_DELAY).await;
            }
        }
        let mut text = serde_json::to_vec(&answer).unwrap_or_default();
        answer.wipe();
        text.push(b'\n');
        let written = writer.write_all(&text).await;
        text.zeroize();
        if written.is_err() || too_long || writer.flush().await.is_err() {
            return;
        }
    }
}

#[cfg(windows)]
pub(crate) use security::current_user_sid;

#[cfg(windows)]
mod security {
    //! A security descriptor that grants the current user everything
    //! and nobody else anything.

    use std::ffi::c_void;
    use std::io;
    use std::ptr;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER,
    };
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub struct OwnerOnly {
        descriptor: PSECURITY_DESCRIPTOR,
        attributes: Box<SECURITY_ATTRIBUTES>,
    }

    // SAFETY: the descriptor is owned by this value alone and never
    // changed after it is made; it is only read by the system.
    unsafe impl Send for OwnerOnly {}

    impl OwnerOnly {
        pub fn new() -> io::Result<Self> {
            let sid = current_user_sid()?;
            // Protected (no inherited entries), one entry: all access
            // for this user.
            let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})")
                .encode_utf16()
                .chain([0])
                .collect();
            let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
            // SAFETY: `sddl` is NUL-terminated; the descriptor the call
            // allocates is freed in `drop`.
            let made = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            };
            if made == 0 {
                return Err(io::Error::last_os_error());
            }
            let attributes = Box::new(SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            });
            Ok(Self {
                descriptor,
                attributes,
            })
        }

        pub fn attributes(&self) -> *mut c_void {
            ptr::from_ref::<SECURITY_ATTRIBUTES>(&self.attributes)
                .cast_mut()
                .cast()
        }
    }

    impl Drop for OwnerOnly {
        fn drop(&mut self) {
            // SAFETY: allocated by the conversion in `new`.
            unsafe { LocalFree(self.descriptor) };
        }
    }

    /// The user the process serving the named pipe `pipe` (a client's
    /// handle) runs as, as an `S-1-…` string.
    pub fn pipe_server_sid(pipe: HANDLE) -> io::Result<String> {
        let mut id = 0u32;
        // SAFETY: a valid pipe handle and out pointer.
        if unsafe { GetNamedPipeServerProcessId(pipe, &mut id) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: plain calls; the handles are closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: a valid process handle and out pointer.
        let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) };
        let result = if opened == 0 {
            Err(io::Error::last_os_error())
        } else {
            let sid = token_user_sid(token);
            // SAFETY: opened above.
            unsafe { CloseHandle(token) };
            sid
        };
        // SAFETY: opened above.
        unsafe { CloseHandle(process) };
        result
    }

    /// The current process's user, as an `S-1-…` string.
    pub fn current_user_sid() -> io::Result<String> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: plain calls with valid out pointers; the token is
        // closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = token_user_sid(token);
        // SAFETY: opened above.
        unsafe { CloseHandle(token) };
        result
    }

    fn token_user_sid(token: HANDLE) -> io::Result<String> {
        let mut length = 0u32;
        // SAFETY: asks for the size only.
        unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut length) };
        // u64s, so that the TOKEN_USER read from it is aligned.
        let mut buffer = vec![0u64; (length as usize).div_ceil(8).max(1)];
        // SAFETY: the buffer holds `length` bytes.
        let read = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call filled the buffer with a TOKEN_USER.
        let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
        let mut text = ptr::null_mut();
        // SAFETY: the SID points into `buffer`; the string the call
        // allocates is freed below.
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a NUL-terminated string from the call.
        let sid = unsafe {
            let length = (0..).take_while(|&i| *text.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(text, length))
        };
        // SAFETY: allocated by the conversion.
        unsafe { LocalFree(text.cast()) };
        Ok(sid)
    }
}

#[cfg(windows)]
mod listener {
    //! A named pipe whose only access rule lets the current user in,
    //! refusing remote clients, created as the pipe's first instance (so
    //! nobody can have made it before, to listen in our place).

    use std::io;
    use std::sync::Arc;

    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use tokio::sync::oneshot;

    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;

    use super::{
        peer, security, serve_connection, AgentAccess, AgentEndpoint, AgentError, CredentialStore,
        ScriptSessions,
    };

    pub struct Listener {
        name: String,
        security: security::OwnerOnly,
        next: NamedPipeServer,
    }

    impl Listener {
        pub fn bind(endpoint: &AgentEndpoint) -> Result<Self, AgentError> {
            let name = endpoint.path().to_string_lossy().into_owned();
            let security = security::OwnerOnly::new()?;
            let next = create(&name, &security, true).map_err(|error| {
                // The pipe exists already.
                if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                    AgentError::InUse(name.clone())
                } else {
                    AgentError::from(error)
                }
            })?;
            Ok(Self {
                name,
                security,
                next,
            })
        }

        pub async fn serve(
            mut self,
            store: Arc<dyn CredentialStore>,
            access: Arc<AgentAccess>,
            sessions: Option<ScriptSessions>,
            mut stop: oneshot::Receiver<()>,
        ) {
            loop {
                tokio::select! {
                    _ = &mut stop => return,
                    connected = self.next.connect() => {
                        // The next client needs an instance to connect to.
                        let next = match create(&self.name, &self.security, false) {
                            Ok(next) => next,
                            Err(error) => {
                                eprintln!("the credential agent stops: {error}");
                                return;
                            }
                        };
                        let client = std::mem::replace(&mut self.next, next);
                        if connected.is_ok() {
                            use std::os::windows::io::AsRawHandle;
                            let asker = Arc::new(peer::of_pipe(client.as_raw_handle()));
                            tokio::spawn(serve_connection(client, store.clone(), access.clone(), sessions.clone(), asker));
                        }
                    }
                }
            }
        }
    }

    fn create(
        name: &str,
        security: &security::OwnerOnly,
        first: bool,
    ) -> io::Result<NamedPipeServer> {
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true);
        // SAFETY: the attributes and the descriptor they point to live in
        // `security`, which outlives the call; the system copies them.
        unsafe { options.create_with_security_attributes_raw(name, security.attributes()) }
    }
}

#[cfg(unix)]
mod listener {
    //! A Unix socket only its owner can open (mode 0600), which also
    //! checks each peer's user id.

    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::Arc;

    use tokio::net::UnixListener;
    use tokio::sync::oneshot;

    use super::{
        peer, serve_connection, AgentAccess, AgentEndpoint, AgentError, CredentialStore,
        ScriptSessions,
    };

    pub struct Listener {
        path: PathBuf,
        owner: u32,
        listener: UnixListener,
    }

    impl Listener {
        pub fn bind(endpoint: &AgentEndpoint) -> Result<Self, AgentError> {
            let path = endpoint.path().to_path_buf();
            if let Some(parent) = path.parent() {
                crate::private::make_folders(parent)?;
            }
            if path.exists() {
                // A socket nobody answers on is left over from a crash.
                if std::os::unix::net::UnixStream::connect(&path).is_ok() {
                    return Err(AgentError::InUse(path.display().to_string()));
                }
                fs::remove_file(&path)?;
            }
            // Made under another name and given its mode there, then moved
            // into place: a client never finds it open to others (it would
            // refuse it).
            let made = path.with_extension(format!("sock.{}", std::process::id()));
            let _ = fs::remove_file(&made);
            let listener = UnixListener::bind(&made)?;
            fs::set_permissions(&made, fs::Permissions::from_mode(0o600))
                .and_then(|()| fs::rename(&made, &path))
                .inspect_err(|_| {
                    let _ = fs::remove_file(&made);
                })?;
            // The user a client must be: this process's own, not the owner
            // of the file now at `path` (read after the rename, another
            // user able to write the folder could have put a socket of
            // theirs there and been trusted; a file system that maps owners
            // could give the wrong one).
            // SAFETY: no arguments, cannot fail.
            let owner = unsafe { libc::geteuid() };
            Ok(Self {
                path,
                owner,
                listener,
            })
        }

        pub async fn serve(
            self,
            store: Arc<dyn CredentialStore>,
            access: Arc<AgentAccess>,
            sessions: Option<ScriptSessions>,
            mut stop: oneshot::Receiver<()>,
        ) {
            loop {
                tokio::select! {
                    _ = &mut stop => break,
                    accepted = self.listener.accept() => {
                        let Ok((stream, _)) = accepted else {
                            // Out of descriptors, say: do not spin.
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            continue;
                        };
                        let Ok(credentials) = stream.peer_cred() else {
                            continue;
                        };
                        if credentials.uid() == self.owner {
                            let process = credentials.pid().and_then(|pid| u32::try_from(pid).ok());
                            let asker = Arc::new(peer::of_process(process));
                            tokio::spawn(serve_connection(stream, store.clone(), access.clone(), sessions.clone(), asker));
                        }
                    }
                }
            }
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(windows)]
type Stream = std::fs::File;
#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;

/// A connection to a running agent.
struct Connection {
    reader: BufReader<Stream>,
    writer: Stream,
}

impl Connection {
    /// `None` if no agent listens at `endpoint`.
    fn open(endpoint: &AgentEndpoint) -> Result<Option<Self>, AgentError> {
        let Some(stream) = connect(endpoint)? else {
            return Ok(None);
        };
        let writer = stream.try_clone()?;
        Ok(Some(Self {
            reader: BufReader::new(stream),
            writer,
        }))
    }

    fn ask(&mut self, request: &Request) -> Result<Answer, AgentError> {
        let mut line = serde_json::to_vec(request).map_err(|e| AgentError::Io(e.to_string()))?;
        line.push(b'\n');
        self.writer.write_all(&line)?;
        self.writer.flush()?;
        self.answer()
    }

    fn answer(&mut self) -> Result<Answer, AgentError> {
        let mut answer = Vec::new();
        (&mut self.reader)
            .take(MAX_ANSWER)
            .read_until(b'\n', &mut answer)?;
        if answer.is_empty() {
            return Err(AgentError::Io("the agent closed the connection".into()));
        }
        let parsed = serde_json::from_slice(&answer)
            .map_err(|error| AgentError::Protocol(error.to_string()));
        answer.zeroize();
        parsed
    }
}

/// Opens the pipe, letting the server identify this process but never act
/// as it, and checks that the server runs as this user (anyone can take a
/// pipe name first).
#[cfg(windows)]
fn connect(endpoint: &AgentEndpoint) -> Result<Option<Stream>, AgentError> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
    use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

    let started = Instant::now();
    let pipe = loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(endpoint.path())
        {
            Ok(file) => break file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            // Between two instances; try again shortly.
            Err(error)
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                    && started.elapsed() < BUSY_WAIT =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error.into()),
        }
    };
    let server = security::pipe_server_sid(pipe.as_raw_handle())?;
    if server != security::current_user_sid()? {
        return Err(AgentError::NotOurs(endpoint.to_string()));
    }
    Ok(Some(pipe))
}

/// Connects to the socket if it is one this user's agent made: a socket
/// (not a file or a link), owned by this user and open to nobody else, as
/// the agent leaves it, whose listener runs as this user. Anything else is
/// refused rather than asked (a data folder shared with others could hold
/// another user's socket).
#[cfg(unix)]
fn connect(endpoint: &AgentEndpoint) -> Result<Option<Stream>, AgentError> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    let path = endpoint.path();
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // SAFETY: no arguments, cannot fail.
    let user = unsafe { libc::geteuid() };
    if !metadata.file_type().is_socket() {
        return Err(AgentError::NotAgent(format!("{endpoint} is not a socket")));
    }
    if metadata.uid() != user {
        return Err(AgentError::NotOurs(endpoint.to_string()));
    }
    let mode = metadata.mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(AgentError::NotAgent(format!(
            "{endpoint} can be opened by other users (mode {mode:o})"
        )));
    }
    let stream = match std::os::unix::net::UnixStream::connect(path) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None)
        }
        Err(error) => return Err(error.into()),
    };
    // The socket could have been swapped since it was looked at.
    if peer_user(&stream)? != user {
        return Err(AgentError::NotOurs(endpoint.to_string()));
    }
    Ok(Some(stream))
}

/// The user id the other end of `stream` runs as.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_user(stream: &std::os::unix::net::UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;

    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the buffer and its length are this function's own.
    let done = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    };
    if done != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(credentials.uid)
}

/// The user id the other end of `stream` runs as.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
fn peer_user(stream: &std::os::unix::net::UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;

    let (mut user, mut group) = (0, 0);
    // SAFETY: both out-parameters are this function's own.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut user, &mut group) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(user)
}

/// The store a running agent serves, read over its pipe. Only reads
/// single profiles and secrets ([`CredentialStore::get`],
/// [`CredentialStore::get_secret`]); everything else is refused. A locked
/// vault on the other side refuses with [`VaultError::Locked`]'s message.
pub struct AgentStore {
    endpoint: AgentEndpoint,
    /// The job's token it asks with, if it has one.
    token: Option<AgentToken>,
    /// The approval of the user's yes it asks with: the one it was given
    /// ([`Self::with_approval`]), until the agent hands out another.
    approval: Arc<Mutex<Option<AgentApproval>>>,
    /// Whether the agent handed out the one it holds now.
    received: Mutex<bool>,
    connection: Mutex<Connection>,
}

impl fmt::Debug for AgentStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentStore")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl AgentStore {
    /// Connects to the agent at `endpoint`; `None` if none is running. It
    /// asks with the token this process was given
    /// ([`AgentToken::from_environment`]): a job's processes have one.
    pub fn connect(endpoint: &AgentEndpoint) -> Result<Option<Self>, AgentError> {
        Self::connect_with(endpoint, AgentToken::from_environment())
    }

    /// Connects to the agent at `endpoint`, asking with `token`.
    pub fn connect_with(
        endpoint: &AgentEndpoint,
        token: Option<AgentToken>,
    ) -> Result<Option<Self>, AgentError> {
        Ok(Connection::open(endpoint)?.map(|connection| Self {
            endpoint: endpoint.clone(),
            token,
            approval: Arc::default(),
            received: Mutex::new(false),
            connection: Mutex::new(connection),
        }))
    }

    /// Asks with `approval`, the user's earlier yes (see
    /// [`AgentApproval`]): a valid one is answered with no question.
    pub fn with_approval(self, approval: Option<AgentApproval>) -> Self {
        *self.approval.lock().unwrap_or_else(PoisonError::into_inner) = approval;
        self
    }

    /// The approval the agent handed out to this connection (the user said
    /// yes to one of its requests), for the program to show next time;
    /// `None` if it handed out none.
    pub fn received_approval(&self) -> Option<AgentApproval> {
        if !*self.received.lock().unwrap_or_else(PoisonError::into_inner) {
            return None;
        }
        self.approval
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn token(&self) -> Option<String> {
        self.token.as_ref().map(|token| token.as_str().to_string())
    }

    fn approval(&self) -> Option<String> {
        self.approval
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|approval| approval.as_str().to_string())
    }

    /// Lookups that ask this app for the secrets a secret manager keeps
    /// (#177): it runs the manager's client, shows who is asked, and reads
    /// the reference from its own store. Each lookup has a connection of its
    /// own, as it can take as long as the user does.
    pub fn secret_lookups(&self) -> SecretLookups {
        let endpoint = self.endpoint.clone();
        let token = self.token();
        let approval = self.approval.clone();
        SecretLookups::elsewhere(move |wanted, folders| {
            let refused = |why: String| FailureReason::AppRefused { why };
            // Read against this process's current folder, not the app's.
            let folders: Vec<PathBuf> = folders.iter().map(|folder| app_folder(folder)).collect();
            if let Some(folder) = folders.iter().find(|folder| folder.to_str().is_none()) {
                return Err(refused(format!(
                    "the name of the folder {} cannot be told to it",
                    folder.display()
                )));
            }
            let connection =
                Connection::open(&endpoint).map_err(|error| refused(error.to_string()))?;
            let mut connection =
                connection.ok_or_else(|| refused("it is no longer running".into()))?;
            let request = Request::Fetch {
                scope: wanted.scope.clone(),
                name: wanted.profile.clone(),
                what: wanted.what,
                folders,
                token: token.clone(),
                approval: approval
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_ref()
                    .map(|approval| approval.as_str().to_string()),
            };
            match connection.ask(&request) {
                Ok(Answer::Secret {
                    value: Some(value), ..
                }) => Ok(value),
                Ok(Answer::Secret { value: None, .. }) => Err(refused(
                    "the profile no longer takes that secret from a secret manager".into(),
                )),
                Ok(Answer::NotFetched { reason }) => Err(reason),
                Ok(Answer::Locked { .. }) => Err(FailureReason::VaultLocked),
                Ok(Answer::Refused { message } | Answer::Failed { message }) => {
                    Err(refused(message))
                }
                Ok(other) => Err(refused(unexpected(&other).to_string())),
                Err(error) => Err(refused(error.to_string())),
            }
        })
    }

    /// Whether the store the agent serves is a vault, and whether it is
    /// unlocked (while [`VaultStatus::Locked`] it gives nothing out).
    pub fn status(&self) -> Result<VaultStatus, AgentError> {
        match self.ask(&Request::Status)? {
            Answer::Status { status } => Ok(status),
            other => Err(unexpected(&other)),
        }
    }

    fn ask(&self, request: &Request) -> Result<Answer, AgentError> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ask(request)
    }

    fn read(&self, request: &Request) -> Result<Answer, StoreError> {
        let answer = self.ask(request);
        if let Some(approval) = answer.as_ref().ok().and_then(Answer::approval) {
            *self.approval.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(AgentApproval::from_text(approval));
            *self.received.lock().unwrap_or_else(PoisonError::into_inner) = true;
        }
        match answer {
            Ok(Answer::Locked { .. }) => Err(StoreError(VaultError::Locked.to_string())),
            Ok(Answer::Refused { message }) => Err(StoreError(format!(
                "the app refused to give it out: {message}"
            ))),
            Ok(Answer::Failed { message }) => Err(StoreError(message)),
            Ok(answer) => Ok(answer),
            Err(error) => Err(StoreError(error.to_string())),
        }
    }
}

/// A script's end of its live sessions (#161): asks the running app, with
/// the run's token ([`AgentToken::from_environment`] in a job's process),
/// for the sessions the user granted it and drives them. Every call waits
/// for its answer; one that the app refuses says why in
/// [`AgentError::Refused`].
pub struct AgentSessions {
    token: Option<AgentToken>,
    connection: Mutex<Connection>,
}

impl fmt::Debug for AgentSessions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentSessions").finish_non_exhaustive()
    }
}

impl AgentSessions {
    /// Connects to the agent at `endpoint`, asking with this process's
    /// token; `None` if no agent listens there.
    pub fn connect(endpoint: &AgentEndpoint) -> Result<Option<Self>, AgentError> {
        Self::connect_with(endpoint, AgentToken::from_environment())
    }

    /// Connects to the agent at `endpoint`, asking with `token`.
    pub fn connect_with(
        endpoint: &AgentEndpoint,
        token: Option<AgentToken>,
    ) -> Result<Option<Self>, AgentError> {
        Ok(Connection::open(endpoint)?.map(|connection| Self {
            token,
            connection: Mutex::new(connection),
        }))
    }

    fn call(&self, call: SessionCall) -> Result<Answer, AgentError> {
        let request = Request::Session {
            token: self.token.as_ref().map(|token| token.as_str().to_string()),
            call,
        };
        let answer = self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ask(&request);
        if let Request::Session {
            call: SessionCall::Send { mut text, .. },
            ..
        } = request
        {
            text.zeroize();
        }
        match answer? {
            Answer::Refused { message } => Err(AgentError::Refused(message)),
            Answer::TimedOut { message } => Err(AgentError::TimedOut(message)),
            Answer::Failed { message } => Err(AgentError::Io(message)),
            answer => Ok(answer),
        }
    }

    fn sessions(&self, call: SessionCall) -> Result<Vec<GrantedSession>, AgentError> {
        match self.call(call)? {
            Answer::Sessions { sessions } => Ok(sessions),
            other => Err(unexpected(&other)),
        }
    }

    fn shown(&self, call: SessionCall) -> Result<Shown, AgentError> {
        match self.call(call)? {
            Answer::Shown { text, dropped } => Ok(Shown { text, dropped }),
            other => Err(unexpected(&other)),
        }
    }

    /// The sessions this run was granted, ended ones with why.
    pub fn list(&self) -> Result<Vec<GrantedSession>, AgentError> {
        self.sessions(SessionCall::List)
    }

    /// Asks the user to let this run drive the open sessions of `hosts`
    /// (none: any of its workspace's): the sessions granted.
    pub fn ask(&self, hosts: &[String]) -> Result<Vec<GrantedSession>, AgentError> {
        self.sessions(SessionCall::Ask {
            hosts: hosts.to_vec(),
        })
    }

    /// Sends `text` into `session`, each line followed by Enter (the last
    /// too if `enter`): see [`ScriptSessions::send`]. Text longer than
    /// [`MAX_SEND_BYTES`] is refused here, unsent.
    pub fn send(&self, session: u64, text: &str, enter: bool) -> Result<Sent, AgentError> {
        if text.len() > MAX_SEND_BYTES {
            return Err(AgentError::Refused(ScriptError::TooLong.to_string()));
        }
        match self.call(SessionCall::Send {
            session,
            text: text.to_string(),
            enter,
        })? {
            Answer::Sent { lines } => Ok(Sent { lines }),
            other => Err(unexpected(&other)),
        }
    }

    /// What `session` showed since the last read, without waiting.
    pub fn read(&self, session: u64) -> Result<Shown, AgentError> {
        self.shown(SessionCall::Read { session })
    }

    /// Waits for `pattern` in what `session` shows, at most `timeout`: see
    /// [`ScriptSessions::expect`].
    pub fn expect(
        &self,
        session: u64,
        pattern: &str,
        timeout: Option<std::time::Duration>,
    ) -> Result<Shown, AgentError> {
        self.shown(SessionCall::Expect {
            session,
            pattern: pattern.to_string(),
            timeout_ms: timeout.map(|timeout| timeout.as_millis() as u64),
        })
    }
}

/// A script's tunnels, opened by the running app over the connections to
/// jump hosts it shares (#125): asked for with the run's token, and open
/// until this is dropped or the job ends.
pub struct AgentTunnels {
    status: serde_json::Value,
    connection: Connection,
}

impl fmt::Debug for AgentTunnels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Its status holds the logins the tunnels take (#667).
        f.debug_struct("AgentTunnels").finish_non_exhaustive()
    }
}

impl Drop for AgentTunnels {
    fn drop(&mut self) {
        wipe_logins(&mut self.status);
    }
}

impl AgentTunnels {
    /// Asks the app listening at `endpoint` for tunnels to `hosts`, and to
    /// `ports` of each besides its SSH port, showing `token`; `None` if no
    /// app listens there. Refused outside a script job, and by an app that
    /// opens none. With `legacy_login`, those with legacy crypto on are
    /// logged in to for the script (#667).
    pub fn open(
        endpoint: &AgentEndpoint,
        token: &AgentToken,
        hosts: &[HostId],
        ports: &[u16],
        legacy_login: bool,
    ) -> Result<Option<Self>, AgentError> {
        let Some(mut connection) = Connection::open(endpoint)? else {
            return Ok(None);
        };
        let answer = connection.ask(&Request::Tunnels {
            token: Some(token.as_str().to_string()),
            hosts: hosts.to_vec(),
            ports: ports.to_vec(),
            legacy_login,
        })?;
        match answer {
            Answer::Tunnels { tunnels } => Ok(Some(Self {
                status: tunnels,
                connection,
            })),
            Answer::Refused { message } | Answer::Failed { message } => {
                Err(AgentError::Refused(message))
            }
            other => Err(unexpected(&other)),
        }
    }

    /// Each host's tunnel, or why it has none, as
    /// [`crate::tunnel::TunnelStatus`] is written.
    pub fn status(&self) -> &serde_json::Value {
        &self.status
    }

    /// Waits for the next thing that goes wrong with them; `None` once they
    /// have ended (the job did, or the app).
    pub fn next_event(&mut self) -> Option<String> {
        match self.connection.answer() {
            Ok(Answer::TunnelEvent { message }) => Some(message),
            _ => None,
        }
    }
}

/// An answer of the wrong kind, as a store error.
fn mismatch(answer: &Answer) -> StoreError {
    StoreError(unexpected(answer).to_string())
}

fn unexpected(answer: &Answer) -> AgentError {
    let kind = match answer {
        Answer::Status { .. } => "status",
        Answer::Profile { .. } => "profile",
        Answer::Secret { .. } => "secret",
        Answer::NotFetched { .. } => "not fetched",
        Answer::Locked { .. } => "locked",
        Answer::Refused { .. } => "refused",
        Answer::Failed { .. } => "failed",
        Answer::Sessions { .. } => "sessions",
        Answer::Sent { .. } => "sent",
        Answer::Shown { .. } => "shown",
        Answer::TimedOut { .. } => "timed out",
        Answer::Tunnels { .. } => "tunnels",
        Answer::TunnelEvent { .. } => "tunnel event",
    };
    AgentError::Protocol(format!("a {kind} answer"))
}

fn read_only() -> StoreError {
    StoreError("the credential agent only gives out profiles and secrets by name".into())
}

impl CredentialStore for AgentStore {
    fn list(&self, _scope: &str) -> Result<Vec<CredentialProfile>, StoreError> {
        Err(read_only())
    }

    fn get(&self, scope: &str, name: &str) -> Result<Option<CredentialProfile>, StoreError> {
        let request = Request::Profile {
            scope: scope.into(),
            name: name.into(),
            token: self.token(),
            approval: self.approval(),
        };
        match self.read(&request)? {
            Answer::Profile { profile, .. } => Ok(profile),
            other => Err(mismatch(&other)),
        }
    }

    fn put(&self, _scope: &str, _profile: &CredentialProfile) -> Result<(), StoreError> {
        Err(read_only())
    }

    fn delete(&self, _scope: &str, _name: &str) -> Result<bool, StoreError> {
        Err(read_only())
    }

    fn secret_names(&self, _scope: &str) -> Result<Vec<String>, StoreError> {
        Err(read_only())
    }

    fn get_secret(&self, scope: &str, name: &str) -> Result<Option<SecretValue>, StoreError> {
        let request = Request::Secret {
            scope: scope.into(),
            name: name.into(),
            token: self.token(),
            approval: self.approval(),
        };
        match self.read(&request)? {
            Answer::Secret { value, .. } => Ok(value),
            other => Err(mismatch(&other)),
        }
    }

    fn put_secret(
        &self,
        _scope: &str,
        _name: &str,
        _value: &SecretValue,
    ) -> Result<(), StoreError> {
        Err(read_only())
    }

    fn delete_secret(&self, _scope: &str, _name: &str) -> Result<bool, StoreError> {
        Err(read_only())
    }

    fn contents(&self) -> Result<StoreContents, StoreError> {
        Err(read_only())
    }

    fn as_one_change(&self, _work: OneChange<'_>) -> Result<(), StoreError> {
        Err(read_only())
    }

    /// As the agent reports it; locked if it cannot be asked.
    fn vault_status(&self) -> VaultStatus {
        self.status().unwrap_or(VaultStatus::Locked)
    }
}

/// A host's login as the headless binary hands it to a script (format 1):
/// the profile its settings resolve to, secrets included. An agent profile
/// carries no secret (`{"kind": "agent"}`, with `"key"` and `"only_this_key"`
/// when the profile names a key): the script's library uses the SSH agent
/// itself, and the Python bridge gives it the named key alone or first
/// (#262).
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct HostCredentials {
    pub format: u32,
    pub host: HostId,
    /// The profile's name as stored.
    pub profile: String,
    pub username: String,
    /// `{"kind": "password", "password"}`, `{"kind": "private_key",
    /// "key_file", "passphrase"}` or `{"kind": "agent"}` (plus `"key"` and
    /// `"only_this_key"` when the profile names a key).
    pub auth: ProfileAuth,
    pub enable_secret: Option<String>,
    /// Where the login was checked to go, for a script that read the
    /// workspace before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<crate::inventory::LoginRoute>,
}

impl HostCredentials {
    pub fn new(host: HostId, mut profile: CredentialProfile) -> Self {
        // Taken out, not copied: what is left wipes itself (#355).
        let auth = std::mem::replace(
            &mut profile.auth,
            ProfileAuth::Agent {
                key: None,
                only_this_key: false,
            },
        );
        Self {
            format: OUTPUT_FORMAT,
            host,
            profile: std::mem::take(&mut profile.name),
            username: std::mem::take(&mut profile.username),
            auth,
            enable_secret: profile.enable_secret.take(),
            place: None,
        }
    }

    /// These, checked for where `workspace` has the host.
    pub fn checked_in(mut self, workspace: &Workspace) -> Self {
        self.place = crate::inventory::LoginRoute::of(workspace, &self.host);
        self
    }
}

impl fmt::Debug for HostCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostCredentials")
            .field("host", &self.host)
            .field("profile", &self.profile)
            .field("username", &self.username)
            .field("auth", &self.auth)
            .finish_non_exhaustive()
    }
}

impl Drop for HostCredentials {
    fn drop(&mut self) {
        let mut profile = CredentialProfile {
            name: String::new(),
            username: String::new(),
            auth: std::mem::replace(
                &mut self.auth,
                ProfileAuth::Agent {
                    key: None,
                    only_this_key: false,
                },
            ),
            enable_secret: self.enable_secret.take(),
        };
        profile.wipe();
    }
}

/// A named secret as the headless binary hands it to a script (format 1).
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct NamedSecret {
    pub format: u32,
    /// As asked for.
    pub name: String,
    pub value: SecretValue,
}

impl NamedSecret {
    pub fn new(name: impl Into<String>, value: SecretValue) -> Self {
        Self {
            format: OUTPUT_FORMAT,
            name: name.into(),
            value,
        }
    }
}

impl fmt::Debug for NamedSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NamedSecret")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Drop for NamedSecret {
    fn drop(&mut self) {
        self.value.wipe();
    }
}

/// Requests that come while a job is being started, the moment made long on
/// purpose (#486). The rest of the agent is tested from outside
/// (`tests/credential_agent*.rs`).
#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use tempfile::TempDir;

    use super::super::access::{JobGrant, REFUSED};
    use super::super::MemoryStore;
    use super::*;

    const SCOPE: &str = "starting-test";
    /// Long enough for a request that is not held back to be answered.
    const A_MOMENT: Duration = Duration::from_millis(400);
    /// How long an answer that comes may take on a busy machine.
    const WITHIN: Duration = Duration::from_secs(60);

    /// The app with its workspace open, a job of it about to be started, and
    /// how often the user was asked (the answer is yes).
    struct App {
        _data: TempDir,
        endpoint: AgentEndpoint,
        access: Arc<AgentAccess>,
        questions: Arc<AtomicUsize>,
        _agent: AgentServer,
    }

    impl App {
        fn new() -> Self {
            let data = TempDir::new().unwrap();
            let store = MemoryStore::new();
            let lab = CredentialProfile {
                name: "lab".into(),
                username: "lab-user".into(),
                auth: ProfileAuth::Password {
                    password: "lab-password".into(),
                },
                enable_secret: None,
            };
            store.put(SCOPE, &lab).unwrap();
            store
                .put_secret(SCOPE, "netbox", &SecretValue::new("t0ken"))
                .unwrap();
            let access = AgentAccess::open_to(SCOPE);
            let questions = Arc::new(AtomicUsize::new(0));
            let (asked, answering) = (questions.clone(), Arc::downgrade(&access));
            access.on_question(move |question| {
                asked.fetch_add(1, Ordering::SeqCst);
                answering
                    .upgrade()
                    .is_some_and(|access| access.answer_question(question.id, true))
            });
            let endpoint = AgentEndpoint::for_data_folder(data.path());
            let agent =
                AgentServer::start(endpoint.clone(), Arc::new(store), access.clone()).unwrap();
            Self {
                _data: data,
                endpoint,
                access,
                questions,
                _agent: agent,
            }
        }

        /// A job whose program is being started now.
        fn starting(&self) -> JobGrant {
            let grant = self.access.grant("job", SCOPE, ["lab".to_string()]);
            grant.starting();
            grant
        }

        fn asked(&self) -> usize {
            self.questions.load(Ordering::SeqCst)
        }

        /// Asks for the login with `token` from this process, on a thread of
        /// its own: what comes of it.
        fn login(&self, token: Option<AgentToken>) -> mpsc::Receiver<Result<String, String>> {
            let endpoint = self.endpoint.clone();
            asks(move || {
                let store = AgentStore::connect_with(&endpoint, token).unwrap().unwrap();
                let profile = store.get(SCOPE, "lab").map_err(|error| error.0)?;
                Ok(profile.expect("it is there").username.clone())
            })
        }
    }

    fn asks<T: Send + 'static>(ask: impl FnOnce() -> T + Send + 'static) -> mpsc::Receiver<T> {
        let (sender, answer) = mpsc::channel();
        thread::spawn(move || sender.send(ask()));
        answer
    }

    fn waits<T: fmt::Debug>(answer: &mpsc::Receiver<T>) {
        let early = answer.recv_timeout(A_MOMENT);
        assert!(early.is_err(), "answered before the job started: {early:?}");
    }

    /// This process's group, as if it were the job's: this process asks as
    /// one of the job's. Windows starts no program before it is known
    /// (`process.rs`).
    #[cfg(unix)]
    fn us() -> Option<super::super::Members> {
        // SAFETY: no arguments, cannot fail.
        Some(super::super::Members::Group(unsafe { libc::getpgrp() }))
    }

    /// Whatever a job's process asks for as it starts, with its token or
    /// without: it waits, and gets what it would get later. None of it is
    /// put to the user, or taken for a stranger's.
    #[cfg(unix)]
    #[test]
    fn what_a_job_asks_for_as_it_starts_is_answered_once_it_is_known() {
        let app = App::new();
        let grant = app.starting();
        let own = || Some(grant.token().clone());
        let logins = [app.login(own()), app.login(None)];
        let secrets = [own(), None].map(|token| {
            let endpoint = app.endpoint.clone();
            asks(move || {
                let store = AgentStore::connect_with(&endpoint, token).unwrap().unwrap();
                let secret = store.get_secret(SCOPE, "netbox");
                secret.map(|value| value.unwrap().expose().to_string())
            })
        });
        let sessions = [own(), None].map(|token| {
            let endpoint = app.endpoint.clone();
            asks(move || {
                let sessions = AgentSessions::connect_with(&endpoint, token).unwrap();
                sessions.unwrap().list().unwrap_err().to_string()
            })
        });
        let (endpoint, token) = (app.endpoint.clone(), grant.token().clone());
        let tunnels = asks(move || {
            let hosts = [HostId::new("r1.yaml")];
            let refused = AgentTunnels::open(&endpoint, &token, &hosts, &[], false);
            refused.expect_err("there are none").to_string()
        });
        // One moment for them all: the wait has an end.
        waits(&tunnels);
        assert!(logins.iter().all(|answer| answer.try_recv().is_err()));
        assert!(secrets.iter().all(|answer| answer.try_recv().is_err()));
        assert!(sessions.iter().all(|answer| answer.try_recv().is_err()));

        grant.admit(us());
        for answer in logins {
            assert_eq!(answer.recv_timeout(WITHIN).unwrap().unwrap(), "lab-user");
        }
        for answer in secrets {
            assert_eq!(answer.recv_timeout(WITHIN).unwrap().unwrap(), "t0ken");
        }
        // This app offers neither: what it says to one of the job's own.
        let [with, without] = sessions.map(|answer| answer.recv_timeout(WITHIN).unwrap());
        assert!(with.contains("offers no live sessions"), "{with}");
        assert!(without.contains("none was shown"), "{without}");
        let tunnels = tunnels.recv_timeout(WITHIN).unwrap();
        assert!(tunnels.contains("opens no tunnels"), "{tunnels}");

        assert_eq!(app.asked(), 0);
        let recent = app.access.recent();
        // The same login or secret asked for twice is one entry.
        let asked: u32 = recent.iter().map(|request| request.count).sum();
        assert_eq!((recent.len(), asked), (5, 7), "{recent:?}");
        for request in recent {
            assert_eq!(request.job.as_deref(), Some("job"), "{request:?}");
            assert!(!request.outside, "{request:?}");
        }
    }

    /// A program outside the job waits too, and is then answered as ever:
    /// after the user's yes, or not at all with the job's token.
    #[test]
    fn a_stranger_is_answered_as_ever_once_the_job_is_given_up() {
        let app = App::new();
        let grant = app.starting();
        let stranger = app.login(None);
        let thief = app.login(Some(grant.token().clone()));
        waits(&stranger);
        waits(&thief);
        assert_eq!(app.asked(), 0);

        drop(grant);
        assert_eq!(stranger.recv_timeout(WITHIN).unwrap().unwrap(), "lab-user");
        assert_eq!(app.asked(), 1);
        let refused = thief.recv_timeout(WITHIN).unwrap().unwrap_err();
        assert!(refused.contains(REFUSED), "{refused}");
    }

    /// A job's script that shows an old token as it starts is refused as the
    /// job's own process, not taken for a stranger with a stolen one.
    #[cfg(unix)]
    #[test]
    fn an_old_token_shown_as_a_job_starts_is_not_a_strangers() {
        let app = App::new();
        let old = app.starting().token().clone();
        let grant = app.starting();
        let answer = app.login(Some(old));
        waits(&answer);
        grant.admit(us());
        let why = answer.recv_timeout(WITHIN).unwrap().unwrap_err();
        assert!(why.contains("not known"), "{why}");
        assert!(!app.access.recent()[0].outside);
    }

    /// Starting a job's program holds back what is asked until the program's
    /// processes are known: here it takes a while to start.
    #[cfg(unix)]
    #[test]
    fn nothing_is_decided_while_a_jobs_program_is_being_started() {
        use std::os::unix::process::CommandExt;

        let app = App::new();
        let grant = Arc::new(app.access.grant("job", SCOPE, ["lab".to_string()]));
        let (started, go_on) = (std::io::pipe().unwrap(), std::io::pipe().unwrap());
        let folder = app.endpoint.path().parent().unwrap();
        let mut command = crate::python::quiet_command("true".as_ref(), folder);
        let (mut says, mut waits_for) = (started.1, go_on.0);
        let ours = std::os::fd::AsRawFd::as_raw_fd(&go_on.1);
        // SAFETY: only system calls on pipes between fork and exec. The end
        // closed is the child's copy: it ends too if this test fails first.
        unsafe {
            command.pre_exec(move || {
                libc::close(ours);
                says.write_all(b"s")?;
                waits_for.read_exact(&mut [0])
            });
        }
        let starting = {
            let grant = grant.clone();
            thread::spawn(move || grant.start(&mut command).map(|mut tree| tree.stop()))
        };
        (&started.0).read_exact(&mut [0]).unwrap();
        // This process is not one of the program's.
        let answers = [app.login(Some(grant.token().clone())), app.login(None)];
        waits(&answers[0]);
        assert!(answers[1].try_recv().is_err());
        assert_eq!(app.asked(), 0);

        (&go_on.1).write_all(b"g").unwrap();
        starting.join().unwrap().unwrap();
        let [thief, stranger] = answers.map(|answer| answer.recv_timeout(WITHIN).unwrap());
        let why = thief.unwrap_err();
        assert!(why.contains("not one of the job's processes"), "{why}");
        assert_eq!(stranger.unwrap(), "lab-user");
        assert_eq!(app.asked(), 1);
    }

    /// The wait has an end. What asks may still be the job's, so it is
    /// refused, never put to the user.
    #[test]
    fn a_job_that_takes_too_long_to_start_is_not_waited_for() {
        let app = App::new();
        let grant = app.starting();
        let answers = [None, Some(grant.token().clone())].map(|token| app.login(token));
        for answer in answers {
            assert!(answer.recv_timeout(WITHIN).unwrap().is_err());
        }
        assert_eq!(app.asked(), 0);
        let mut why: Vec<_> = app.access.recent().into_iter().map(|r| r.refused).collect();
        why.sort();
        assert_eq!(
            why.iter().flatten().collect::<Vec<_>>(),
            [
                "a job was being started, and its processes were not known in time",
                "the job has not started",
            ]
        );
    }
}
