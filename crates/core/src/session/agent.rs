//! SSH agents: reaching the one a target names and listing its keys.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::agent::{AgentIdentity, AgentSessionBinding};
use russh::keys::{Algorithm, Certificate, HashAlg, PublicKey};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::Instant;

use super::{AgentError, AgentKeyChoice, SshAgent};
use crate::policy::AgentForwarding;

/// The Windows OpenSSH agent's named pipe.
const OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

/// The variable naming the SSH agent to use, as OpenSSH reads it.
const SSH_AUTH_SOCK: &str = "SSH_AUTH_SOCK";

/// How long an agent may take to answer when asked for its keys.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// The same while a device waits for the forwarded agent: the session's
/// connection stands still meanwhile.
const FORWARD_LIST_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the agent may still take to answer once the device has no more
/// to ask: it may be waiting for a touch, a PIN or a yes.
const LAST_ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

/// The longest message either side may send: OpenSSH's own limit.
const MESSAGE_MAX: usize = 256 * 1024;

/// The kinds of message of the agent protocol that are looked at here.
const FAILURE: u8 = 5;
const REQUEST_IDENTITIES: u8 = 11;
const SIGN_REQUEST: u8 = 13;
const EXTENSION: u8 = 27;

/// The extension that tells an agent which server a connection serves.
const SESSION_BIND: &str = "session-bind@openssh.com";

pub(super) type Client = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// A key an agent holds, or an OpenSSH certificate of one.
pub(super) enum Identity {
    Key(PublicKey),
    Certificate(Box<Certificate>),
}

impl Identity {
    /// The algorithm of the key (a certificate's: the key it certifies).
    pub fn algorithm(&self) -> Algorithm {
        match self {
            Self::Key(key) => key.algorithm(),
            Self::Certificate(certificate) => certificate.algorithm(),
        }
    }
}

/// A key an agent holds, as it is listed (#122): what a profile picks its
/// key from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AgentKey {
    /// `SHA256:...`; a certificate's is its key's.
    pub fingerprint: String,
    /// The algorithm of the key (`ssh-ed25519`, `ssh-rsa`, ...).
    pub algorithm: String,
    /// The comment the agent keeps with the key (often a file name or an
    /// e-mail address); may be empty.
    pub comment: String,
    /// Whether this is an OpenSSH certificate of the key.
    pub certificate: bool,
}

/// A key the agent holds, with its comment.
pub(super) struct Held {
    pub identity: Identity,
    pub comment: String,
}

impl Held {
    fn fingerprint(&self) -> String {
        match &self.identity {
            Identity::Key(key) => key.fingerprint(HashAlg::Sha256).to_string(),
            Identity::Certificate(certificate) => PublicKey::from(certificate.public_key().clone())
                .fingerprint(HashAlg::Sha256)
                .to_string(),
        }
    }

    /// Whether `wanted` is this key's fingerprint, with or without
    /// `SHA256:`.
    fn has_fingerprint(&self, wanted: &str) -> bool {
        let fingerprint = self.fingerprint();
        wanted == fingerprint || fingerprint.strip_prefix("SHA256:") == Some(wanted)
    }

    fn listed(&self) -> AgentKey {
        AgentKey {
            fingerprint: self.fingerprint(),
            algorithm: self.identity.algorithm().to_string(),
            comment: self.comment.clone(),
            certificate: matches!(self.identity, Identity::Certificate(_)),
        }
    }
}

/// A running agent and the keys it holds.
pub(super) struct Agent {
    /// This agent alone, where [`SshAgent::System`] may name several.
    pub which: SshAgent,
    pub client: Client,
    /// In the agent's order, certificates among them.
    pub keys: Vec<Held>,
}

/// The keys of the agents `which` names, for the Logins view to pick
/// from. An agent holding no key lists none.
pub async fn list_agent_keys(which: &SshAgent) -> Result<Vec<AgentKey>, AgentError> {
    match open(which, None).await {
        Ok((agents, _)) => Ok(agents
            .iter()
            .flat_map(|agent| agent.keys.iter().map(Held::listed))
            .collect()),
        Err(AgentError::NoKeys) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Whether the agents `which` names hold `key` (or a certificate of it)
/// now: one that was removed, or an agent that was locked or stopped, no
/// longer lets a login it made be used again (#125).
pub(super) async fn holds(which: &SshAgent, key: &PublicKey) -> bool {
    let Ok((agents, _)) = open(which, None).await else {
        return false;
    };
    agents
        .iter()
        .flat_map(|agent| &agent.keys)
        .any(|held| match &held.identity {
            Identity::Key(held) => held.key_data() == key.key_data(),
            Identity::Certificate(certificate) => certificate.public_key() == key.key_data(),
        })
}

/// The public key `choice` names among the keys of the agents `which`
/// names (#262): the key itself, also when the agent holds only a
/// certificate of it. `None` when no agent holds such a key and `choice`
/// is not "only this key" (which fails instead, as an SSH session does).
pub(super) async fn chosen_public_key(
    which: &SshAgent,
    choice: &AgentKeyChoice,
) -> Result<Option<PublicKey>, AgentError> {
    let (agents, missing) = open(which, Some(choice)).await?;
    if missing.is_some() {
        return Ok(None);
    }
    // `choose` put the named key's entries first, certificates before it.
    Ok(agents
        .first()
        .and_then(|agent| agent.keys.first())
        .map(|held| match &held.identity {
            Identity::Key(key) => key.clone(),
            Identity::Certificate(certificate) => PublicKey::from(certificate.public_key().clone()),
        }))
}

/// The agent the system's OpenSSH client uses with `environment` added to
/// this process's (#262): the one `SSH_AUTH_SOCK` names there, else the
/// one it names in this process (on Windows only a named pipe counts, as
/// for [`SshAgent::System`]), else on Windows the Windows OpenSSH agent
/// (the client does not talk to Pageant).
pub(super) fn openssh_client_agent(environment: &[(String, String)]) -> SshAgent {
    let given = environment
        .iter()
        .rev()
        .find(|(name, _)| name == SSH_AUTH_SOCK)
        .map(|(_, value)| std::ffi::OsString::from(value))
        .filter(|value| !value.is_empty());
    let given = given.or_else(|| {
        std::env::var_os(SSH_AUTH_SOCK)
            .filter(|value| !value.is_empty() && (!cfg!(windows) || is_named_pipe(value)))
    });
    match given {
        Some(path) => SshAgent::At(path.into()),
        None if cfg!(windows) => SshAgent::At(OPENSSH_AGENT_PIPE.into()),
        None => SshAgent::System,
    }
}

/// Puts the keys in the order to try them (#122): the named key's
/// certificates, then the key itself, then (unless `only`) the others in
/// the agent's order; an agent holding the named key goes first. Gives the
/// name back if no agent holds such a key.
fn choose(agents: &mut Vec<Agent>, choice: &AgentKeyChoice) -> Option<String> {
    let wanted = choice.key.trim();
    // The name is resolved once to one key: the first held entry with that
    // fingerprint, else the first with that comment (several keys may share
    // a comment). A certificate answers to its key's fingerprint.
    let held = || agents.iter().flat_map(|agent| agent.keys.iter());
    let resolved = if wanted.is_empty() {
        None
    } else {
        held()
            .find(|held| held.has_fingerprint(wanted))
            .or_else(|| held().find(|held| !held.comment.is_empty() && held.comment == wanted))
            .map(Held::fingerprint)
    };
    let Some(resolved) = resolved else {
        return Some(choice.key.clone());
    };
    for agent in agents.iter_mut() {
        let (mut named, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut agent.keys)
            .into_iter()
            .partition(|held| held.fingerprint() == resolved);
        // Certificates first (the sort is stable).
        named.sort_by_key(|held| matches!(held.identity, Identity::Key(_)));
        agent.keys = named;
        if !choice.only {
            agent.keys.extend(rest);
        }
    }
    // Agents holding the named key before those that do not; a stable sort
    // keeps the others in order. Those left with no key are dropped.
    let named_in = |agent: &Agent| {
        agent
            .keys
            .first()
            .is_some_and(|held| held.fingerprint() == resolved)
    };
    agents.sort_by_key(|agent| !named_in(agent));
    agents.retain(|agent| !agent.keys.is_empty());
    None
}

/// Reaches every agent `which` names that runs, with their keys, in the
/// order to try them. Fails if none runs, or if none holds a key, or if
/// `choice` says "only this key" and none holds it. Also gives the name of a
/// chosen key no agent holds (when it is not "only": the others are tried).
pub(super) async fn open(
    which: &SshAgent,
    choice: Option<&AgentKeyChoice>,
) -> Result<(Vec<Agent>, Option<String>), AgentError> {
    let endpoints = endpoints(which);
    if endpoints.is_empty() {
        return Err(AgentError::NotRunning(format!(
            "{SSH_AUTH_SOCK} is not set"
        )));
    }
    let mut agents = Vec::new();
    let mut problems = Vec::new();
    for endpoint in endpoints {
        match tokio::time::timeout(LIST_TIMEOUT, endpoint.open()).await {
            Ok(Ok(agent)) => agents.push(agent),
            Ok(Err(problem)) => problems.push(format!("{endpoint}: {problem}")),
            Err(_) => problems.push(format!("{endpoint}: did not answer")),
        }
    }
    if agents.is_empty() {
        return Err(AgentError::NotRunning(problems.join("; ")));
    }
    if agents.iter().all(|agent| agent.keys.is_empty()) {
        return Err(AgentError::NoKeys);
    }
    let missing = choice.and_then(|choice| choose(&mut agents, choice));
    match (choice, missing) {
        (Some(choice), Some(key)) if choice.only => Err(AgentError::KeyNotFound { key, tried: 0 }),
        (_, missing) => Ok((agents, missing)),
    }
}

/// Where an agent listens.
enum Endpoint {
    /// A named pipe (Windows) or Unix socket.
    Socket(PathBuf),
    Pageant,
}

/// The agents to try for `which`, in order.
fn endpoints(which: &SshAgent) -> Vec<Endpoint> {
    match which {
        SshAgent::At(path) => vec![Endpoint::Socket(path.clone())],
        SshAgent::Pageant => vec![Endpoint::Pageant],
        // As OpenSSH does: the variable wins; on Windows the OpenSSH
        // agent's pipe is the default, and PuTTY users run Pageant. On
        // Windows only a named pipe counts: shells such as Git Bash set the
        // variable to a Unix socket path that native programs cannot use.
        SshAgent::System => match std::env::var_os(SSH_AUTH_SOCK)
            .filter(|v| !v.is_empty() && (!cfg!(windows) || is_named_pipe(v)))
        {
            Some(path) => vec![Endpoint::Socket(path.into())],
            None if cfg!(windows) => vec![
                Endpoint::Socket(OPENSSH_AGENT_PIPE.into()),
                Endpoint::Pageant,
            ],
            None => Vec::new(),
        },
    }
}

/// Whether `path` names a Windows named pipe (`\\.\pipe\...`, with either
/// slash).
fn is_named_pipe(path: &std::ffi::OsStr) -> bool {
    let path = path.to_string_lossy().replace('/', r"\");
    path.to_ascii_lowercase().starts_with(r"\\.\pipe\")
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Socket(path) if path.as_os_str() == OPENSSH_AGENT_PIPE => {
                f.write_str("the Windows OpenSSH agent")
            }
            Self::Socket(path) => write!(f, "the agent at {}", path.display()),
            Self::Pageant => f.write_str("Pageant"),
        }
    }
}

impl Endpoint {
    /// This agent and no other, as a target names it.
    fn alone(&self) -> SshAgent {
        match self {
            Self::Socket(path) => SshAgent::At(path.clone()),
            Self::Pageant => SshAgent::Pageant,
        }
    }

    /// Connects and lists the keys; the error says what went wrong.
    async fn open(&self) -> Result<Agent, String> {
        let mut client = match self {
            Self::Socket(path) => connect_socket(path).await,
            Self::Pageant => connect_pageant().await,
        }
        .map_err(describe)?;
        let identities = client
            .request_identities()
            .await
            .map_err(|error| match self {
                // Without Pageant, its client only fails once asked something.
                Self::Pageant => "not running".to_owned(),
                Self::Socket(_) => describe(error),
            })?;
        let keys = identities
            .into_iter()
            .map(|identity| match identity {
                AgentIdentity::PublicKey { key, comment } => Held {
                    identity: Identity::Key(key),
                    comment,
                },
                AgentIdentity::Certificate {
                    certificate,
                    comment,
                } => Held {
                    identity: Identity::Certificate(Box::new(certificate)),
                    comment,
                },
            })
            .collect();
        Ok(Agent {
            which: self.alone(),
            client,
            keys,
        })
    }
}

/// A connection to the agent `which` names, as a byte stream: what a
/// forwarded agent channel is joined to. Where it names several, the first
/// that holds a key: the Windows OpenSSH agent may run with none while the
/// keys are in Pageant (#543). When none holds one, the first that answers.
/// The agent is told first that its requests come from the server `binding`
/// is of, as OpenSSH does: some keys may be used from this computer only.
pub(super) async fn connect_stream(
    which: &SshAgent,
    binding: &AgentSessionBinding,
    _allowed: AgentForwarding,
) -> Result<Box<dyn AgentStream + Send + Unpin>, AgentError> {
    let mut endpoints = endpoints(which);
    if endpoints.len() > 1 {
        let mut with_a_key = None;
        for (index, endpoint) in endpoints.iter().enumerate() {
            let listed = tokio::time::timeout(FORWARD_LIST_TIMEOUT, endpoint.open()).await;
            if matches!(listed, Ok(Ok(agent)) if !agent.keys.is_empty()) {
                with_a_key = Some(index);
                break;
            }
        }
        if let Some(index) = with_a_key {
            endpoints.swap(0, index);
        }
    }
    let mut problems = Vec::new();
    for endpoint in endpoints {
        let connect = async || match &endpoint {
            Endpoint::Socket(path) => connect_socket(path).await,
            Endpoint::Pageant => connect_pageant().await,
        };
        let bound = async {
            let mut client = connect().await?;
            // An agent that knows nothing of servers has no key that is for
            // some of them only. It says no, or hangs up, as the one of older
            // Windows may.
            match client.bind_session(binding, true).await {
                Ok(()) | Err(russh::keys::Error::AgentFailure) => Ok(client.into_inner()),
                Err(_) => connect().await.map(|client| client.into_inner()),
            }
        };
        match tokio::time::timeout(FORWARD_LIST_TIMEOUT, bound).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => problems.push(format!("{endpoint}: {}", describe(error))),
            Err(_) => problems.push(format!("{endpoint}: did not answer")),
        }
    }
    Err(AgentError::NotRunning(problems.join("; ")))
}

/// Asks the agent what the device asks and gives its answers back, one at a
/// time, until either is done. Only what the user said yes to is asked
/// ([`may_ask`]). The agent is not waited for once the device has hung up:
/// a Windows named pipe cannot say "nothing more to come", so the agent
/// would wait too, and every use left a connection to it open for as long
/// as the app ran (#543).
pub(super) async fn join(device: impl AsyncRead + AsyncWrite, agent: impl AsyncRead + AsyncWrite) {
    let (from_device, mut to_device) = tokio::io::split(device);
    let (from_agent, mut to_agent) = tokio::io::split(agent);
    let _ = answer(
        Messages::new(from_device),
        &mut to_device,
        Messages::new(from_agent),
        &mut to_agent,
    )
    .await;
    let _ = to_agent.shutdown().await;
    let _ = to_device.shutdown().await;
}

async fn answer(
    mut device: Messages<impl AsyncRead + Unpin>,
    to_device: &mut (impl AsyncWrite + Unpin),
    mut agent: Messages<impl AsyncRead + Unpin>,
    to_agent: &mut (impl AsyncWrite + Unpin),
) -> std::io::Result<()> {
    loop {
        let question = loop {
            if let Some(question) = device.next()? {
                break question;
            }
            if device.ended {
                return Ok(());
            }
            tokio::select! {
                read = device.read() => read?,
                read = agent.read() => {
                    // It was asked nothing: it hung up, or is no agent.
                    read?;
                    return Ok(());
                }
            }
        };
        if !may_ask(&question) {
            to_device.write_all(&[0, 0, 0, 1, FAILURE]).await?;
            to_device.flush().await?;
            continue;
        }
        to_agent.write_all(&question).await?;
        to_agent.flush().await?;
        let mut until = device.ended.then(|| Instant::now() + LAST_ANSWER_TIMEOUT);
        let answer = loop {
            if let Some(answer) = agent.next()? {
                break answer;
            }
            if agent.ended {
                return Ok(());
            }
            tokio::select! {
                read = agent.read() => read?,
                read = device.read(), if !device.ended && device.held.len() < MESSAGE_MAX => {
                    read?;
                    if device.ended {
                        until = Some(Instant::now() + LAST_ANSWER_TIMEOUT);
                    }
                }
                () = tokio::time::sleep_until(until.unwrap_or_else(Instant::now)),
                    if until.is_some() => return Ok(()),
            }
        };
        to_device.write_all(&answer).await?;
        to_device.flush().await?;
    }
}

/// Whether a device may ask the agent this, a whole message with its length:
/// which keys it holds, to sign with one, and to tell it of a server further
/// on (which can only narrow what the agent does). Not to add or remove
/// keys, nor to lock it: nobody said yes to that.
fn may_ask(message: &[u8]) -> bool {
    match message.get(4) {
        Some(&(REQUEST_IDENTITIES | SIGN_REQUEST)) => true,
        Some(&EXTENSION) => {
            let name = SESSION_BIND.as_bytes();
            message[5..]
                .strip_prefix(&u32::try_from(name.len()).unwrap_or(u32::MAX).to_be_bytes())
                .is_some_and(|rest| rest.starts_with(name))
        }
        _ => false,
    }
}

/// The messages of the agent protocol that one side sends: each a length of
/// four bytes and that many bytes, the first its kind.
struct Messages<R> {
    from: R,
    /// What was read and not taken yet.
    held: Vec<u8>,
    /// Whether nothing more comes.
    ended: bool,
}

impl<R: AsyncRead + Unpin> Messages<R> {
    fn new(from: R) -> Self {
        Self {
            from,
            held: Vec::new(),
            ended: false,
        }
    }

    /// Waits for more to arrive. Loses nothing when it is dropped before.
    async fn read(&mut self) -> std::io::Result<()> {
        self.ended = self.from.read_buf(&mut self.held).await? == 0;
        Ok(())
    }

    /// The next message, with its length, if it is all there.
    fn next(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        let Some(length) = self.held.first_chunk::<4>() else {
            return Ok(None);
        };
        let length = usize::try_from(u32::from_be_bytes(*length)).unwrap_or(usize::MAX);
        if length == 0 || length > MESSAGE_MAX {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        if self.held.len() < 4 + length {
            return Ok(None);
        }
        let rest = self.held.split_off(4 + length);
        Ok(Some(std::mem::replace(&mut self.held, rest)))
    }
}

fn describe(error: russh::keys::Error) -> String {
    match error {
        russh::keys::Error::IO(error) if error.kind() == std::io::ErrorKind::NotFound => {
            "not running".to_owned()
        }
        error => error.to_string(),
    }
}

#[cfg(windows)]
async fn connect_socket(path: &std::path::Path) -> Result<Client, russh::keys::Error> {
    Ok(AgentClient::connect_named_pipe(path).await?.dynamic())
}

#[cfg(unix)]
async fn connect_socket(path: &std::path::Path) -> Result<Client, russh::keys::Error> {
    Ok(AgentClient::connect_uds(path).await?.dynamic())
}

#[cfg(windows)]
async fn connect_pageant() -> Result<Client, russh::keys::Error> {
    Ok(AgentClient::connect_pageant().await?.dynamic())
}

#[cfg(not(windows))]
async fn connect_pageant() -> Result<Client, russh::keys::Error> {
    Err(russh::keys::Error::IO(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Pageant runs only on Windows",
    )))
}

#[cfg(test)]
mod tests {
    use tokio::io::duplex;

    use super::*;

    /// A message of `kind` holding `rest`.
    fn message(kind: u8, rest: &[u8]) -> Vec<u8> {
        let length = u32::try_from(1 + rest.len()).unwrap();
        [&length.to_be_bytes()[..], &[kind], rest].concat()
    }

    /// The device asks, and hangs up at once; the agent, as one on a named
    /// pipe, cannot see that.
    #[tokio::test(start_paused = true)]
    async fn a_slow_last_answer_still_arrives_and_then_the_agent_is_let_go() {
        let (mut device, device_end) = duplex(64);
        let (mut agent, agent_end) = duplex(64);
        let joined = tokio::spawn(join(device_end, agent_end));

        let question = message(SIGN_REQUEST, b"question");
        device.write_all(&question).await.unwrap();
        device.shutdown().await.unwrap();
        let mut asked = vec![0; question.len()];
        agent.read_exact(&mut asked).await.unwrap();
        assert_eq!(asked, question);

        // Someone looks for the security key first.
        tokio::time::sleep(LAST_ANSWER_TIMEOUT / 2).await;
        agent.write_all(&message(14, b"answer")).await.unwrap();
        let mut answered = Vec::new();
        device.read_to_end(&mut answered).await.unwrap();
        assert_eq!(answered, message(14, b"answer"));

        tokio::time::timeout(LAST_ANSWER_TIMEOUT, joined)
            .await
            .expect("the agent is let go")
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn an_agent_that_never_answers_is_let_go_after_the_device_is_done() {
        let (mut device, device_end) = duplex(64);
        let (_agent, agent_end) = duplex(64);
        let joined = tokio::spawn(join(device_end, agent_end));

        device
            .write_all(&message(REQUEST_IDENTITIES, b""))
            .await
            .unwrap();
        device.shutdown().await.unwrap();

        tokio::time::timeout(LAST_ANSWER_TIMEOUT * 2, joined)
            .await
            .expect("the agent is let go")
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn an_agent_that_hangs_up_ends_the_devices_channel() {
        let (mut device, device_end) = duplex(64);
        let (agent, agent_end) = duplex(64);
        let joined = tokio::spawn(join(device_end, agent_end));
        drop(agent);
        assert_eq!(device.read(&mut [0; 8]).await.unwrap(), 0);
        tokio::time::timeout(Duration::from_secs(2), joined)
            .await
            .expect("nothing is waited for")
            .unwrap();
    }

    /// Only a list, a signature and the servers further on: the rest is
    /// answered with a no, in its turn, and never reaches the agent.
    #[tokio::test(start_paused = true)]
    async fn the_device_cannot_change_what_the_agent_holds() {
        const REMOVE_ALL: u8 = 19;
        const LOCK: u8 = 22;
        let (mut device, device_end) = duplex(1024);
        let (mut agent, agent_end) = duplex(1024);
        let joined = tokio::spawn(join(device_end, agent_end));

        let bind = [
            &24_u32.to_be_bytes()[..],
            SESSION_BIND.as_bytes(),
            b"details",
        ]
        .concat();
        let list = message(REQUEST_IDENTITIES, b"");
        let bind = message(EXTENSION, &bind);
        let questions = [
            message(REMOVE_ALL, b""),
            list.clone(),
            message(LOCK, b"passphrase"),
            message(EXTENSION, b"\0\0\0\x05other"),
            bind.clone(),
        ];
        device.write_all(&questions.concat()).await.unwrap();
        for asked in [list, bind] {
            let mut read = vec![0; asked.len()];
            agent.read_exact(&mut read).await.unwrap();
            assert_eq!(read, asked);
            agent.write_all(&message(12, b"yes")).await.unwrap();
        }
        device.shutdown().await.unwrap();

        let mut answers = Vec::new();
        device.read_to_end(&mut answers).await.unwrap();
        let (yes, no) = (message(12, b"yes"), message(FAILURE, b""));
        assert_eq!(
            answers,
            [no.clone(), yes.clone(), no.clone(), no, yes].concat()
        );
        joined.await.unwrap();
        let mut rest = Vec::new();
        agent.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty(), "{rest:?}");
    }
}
