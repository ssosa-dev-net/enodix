//! The lab check of logins that ask a question (#85): a Linux node where PAM
//! asks a password and then a one-time code, an account whose password has
//! expired, a TACACS+ server in front of a cEOS asking a one-time code, and a
//! device behind a jump host that asks one (`lab/logins/`). The lab file
//! lists them under `login_nodes` (they are not `devices`: no prompt to
//! drive, no platform check).
//!
//! Per node, through the lab's jump host, with the core's public API as the
//! app uses it (a host file, a credential profile, `Profiles::profile_target`,
//! a session opened as a terminal opens it; the checks answer its questions
//! the way a user would, so the core's own rule is tested: the stored
//! password answers a question for the login's own password, every other
//! question reaches the user):
//!
//! - a one-time code (`pam-otp`, `tacacs-otp`, `jump-otp`):
//!   1. a terminal login shows the node's question (the code's, or for
//!      TACACS+ the `Password+OTP: ` prompt) and the right answer logs in;
//!   2. a wrong code fails with "authentication failed" and the app asks
//!      nothing more, and the account is not locked afterwards: the nodes
//!      lock an account after two failed logins (`pam_faillock`,
//!      `deny=2`), so a login with the right code right after still works
//!      only if the app made exactly one attempt;
//!   3. a job on the host leaves it out, and the reason names the question
//!      ("the login asked ..., a job never answers login questions");
//! - an expired password (`pam-expired`): a terminal login shows the change
//!   request, as a login question or in the terminal (where OpenSSH's sshd
//!   shows it: it runs `passwd` on the session's terminal), and the app
//!   answers none of it; a job does not finish the host.
//!
//! The code of a node is the TOTP of its secret (the lab's fixed one by
//! default, the same as in `lab/logins/pam/start.sh`), or a fixed `code`
//! (the in-process tests use one). The clocks of this computer and of the
//! node must agree to within a TOTP step (30 s).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use enodix_core::job::JobStep;
use enodix_core::session::{
    CloseReason, HostKeyDecision, LoginPrompt, OpenError, OpenOptions, SessionEvent,
    SessionManager, SessionState, SessionTarget, SshTarget,
};
use enodix_core::workspace::HostId;
use hmac::{KeyInit, Mac};
use serde::Deserialize;

use super::{plain, LabRun, Outcome, SIZE};

/// The one-time code secret of the lab's PAM and TACACS+ nodes
/// (`lab/logins/`): base32, as authenticator apps take it.
pub const LAB_SECRET: &str = "ENODIXLABTESTSEC";

/// The snippet a job tries to run on a login node (never reached).
pub const SNIPPET: &str = "lab-login-probe";

/// Which login a node has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoginKind {
    /// PAM asks the password, then a one-time code.
    PamOtp,
    /// PAM accepts the password but requires a new one.
    PamExpired,
    /// A cEOS whose logins TACACS+ decides; the server asks one question,
    /// the password with the one-time code behind it.
    TacacsOtp,
    /// A device behind the jump host `via`, which asks a one-time code.
    JumpOtp,
}

impl LoginKind {
    fn default_username(self) -> &'static str {
        match self {
            Self::PamOtp => "otp",
            Self::PamExpired => "expired",
            Self::TacacsOtp => "enodixtac",
            Self::JumpOtp => "root",
        }
    }

    /// The platform of the host file: jobs need one to plan the host.
    fn default_platform(self) -> &'static str {
        match self {
            Self::TacacsOtp => "eos",
            _ => "frr",
        }
    }

    /// A word of the question the login asks, lower case.
    fn default_question(self) -> &'static str {
        match self {
            Self::PamOtp | Self::JumpOtp => "verification code",
            Self::TacacsOtp => "otp",
            Self::PamExpired => "password",
        }
    }
}

/// Where a node's one-time code comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Code {
    /// Always this code.
    Fixed(String),
    /// The TOTP (RFC 6238, SHA-1, six digits, 30 s) of this base32 secret.
    Totp(String),
}

impl Code {
    fn now(&self) -> Result<String, String> {
        match self {
            Self::Fixed(code) => Ok(code.clone()),
            Self::Totp(secret) => {
                let seconds = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|error| error.to_string())?
                    .as_secs();
                totp(secret, seconds, 6)
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginFile {
    name: String,
    kind: LoginKind,
    address: String,
    port: Option<u16>,
    /// Default by kind (`otp`, `expired`, `enodixtac`; `root` behind a jump
    /// host).
    username: Option<String>,
    password: Option<String>,
    /// Default `ENODIX_LAB_PASSWORD`.
    password_env: Option<String>,
    /// A fixed code, in place of the TOTP.
    code: Option<String>,
    /// The base32 TOTP secret (default [`LAB_SECRET`]).
    otp_secret: Option<String>,
    /// Behind this login node (`jump-otp` only, and then required).
    via: Option<String>,
    /// A word of the question the node asks (any case); default by kind.
    question: Option<String>,
    /// The platform the job plans the host with (default by kind).
    platform: Option<String>,
}

/// One login node of the lab file.
#[derive(Debug)]
pub struct LoginNode {
    /// Also its host file's stem in the suite's workspace.
    pub name: String,
    pub kind: LoginKind,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub code: Code,
    /// The login node a `jump-otp` host is behind.
    pub via: Option<String>,
    pub question: String,
    pub platform: String,
}

impl LoginNode {
    /// `earlier` are the nodes parsed before this one (a `via` names one).
    #[allow(clippy::type_complexity)]
    pub(super) fn parse(
        file: LoginFile,
        earlier: &[LoginNode],
        taken: &dyn Fn(&str) -> bool,
        secret: &dyn Fn(Option<String>, Option<String>, &str, &str) -> Result<String, String>,
    ) -> Result<LoginNode, String> {
        let name = file.name;
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(format!(
                "login node name {name:?}: use letters, digits, '-' and '_' only"
            ));
        }
        if name.starts_with('_') || name.eq_ignore_ascii_case(super::JUMP_PROFILE) {
            return Err(format!("login node name {name:?} is reserved by the suite"));
        }
        if taken(&name) {
            return Err(format!("{name} is listed twice"));
        }
        if file.address.is_empty()
            || file
                .address
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\\')
        {
            return Err(format!("login node {name}: bad address {:?}", file.address));
        }
        let password = secret(
            file.password,
            file.password_env,
            super::PASSWORD_ENV,
            &format!("login node {name} has no password"),
        )?;
        let code = match (file.code, file.otp_secret) {
            (Some(_), Some(_)) => {
                return Err(format!("login node {name}: give `code` or `otp_secret`"))
            }
            (Some(code), None) => Code::Fixed(code),
            (None, Some(secret)) => Code::Totp(secret),
            (None, None) => Code::Totp(LAB_SECRET.into()),
        };
        if let Code::Totp(secret) = &code {
            totp(secret, 0, 6).map_err(|error| format!("login node {name}: {error}"))?;
        }
        let via = match (file.kind, file.via) {
            (LoginKind::JumpOtp, None) => {
                return Err(format!("login node {name}: a jump-otp node needs `via`"))
            }
            (LoginKind::JumpOtp, Some(via)) => Some(via),
            (_, Some(_)) => {
                return Err(format!("login node {name}: only jump-otp nodes have `via`"))
            }
            (_, None) => None,
        };
        // A host behind a login node asks the same code, as its own.
        let code = match &via {
            None => code,
            Some(via) => {
                let jump = earlier
                    .iter()
                    .find(|node| node.name.eq_ignore_ascii_case(via))
                    .ok_or_else(|| {
                        format!("login node {name}: via {via:?} is no login node listed before it")
                    })?;
                if !matches!(jump.kind, LoginKind::PamOtp) {
                    return Err(format!(
                        "login node {name}: via {via:?} is not a pam-otp node"
                    ));
                }
                jump.code.clone()
            }
        };
        Ok(LoginNode {
            kind: file.kind,
            address: file.address,
            port: file.port.unwrap_or(22),
            username: file
                .username
                .unwrap_or_else(|| file.kind.default_username().into()),
            password,
            code,
            via: via.map(|via| {
                earlier
                    .iter()
                    .find(|node| node.name.eq_ignore_ascii_case(&via))
                    .map(|node| node.name.clone())
                    .unwrap_or(via)
            }),
            question: file
                .question
                .unwrap_or_else(|| file.kind.default_question().into())
                .to_lowercase(),
            platform: file
                .platform
                .unwrap_or_else(|| file.kind.default_platform().into()),
            name,
        })
    }

    pub fn host_id(&self) -> HostId {
        HostId::new(format!("{}.yaml", self.name))
    }

    /// What answers the node's question with `code`: TACACS+ asks one
    /// question, for the password and the code together.
    fn answer(&self, code: &str) -> String {
        match self.kind {
            LoginKind::TacacsOtp => format!("{}{code}", self.password),
            _ => code.to_owned(),
        }
    }
}

/// The base32 (RFC 4648, no padding needed) `text` as bytes.
fn base32(text: &str) -> Result<Vec<u8>, String> {
    let mut bits = 0u32;
    let mut have = 0;
    let mut out = Vec::new();
    for c in text.trim_end_matches('=').chars() {
        let value = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return Err(format!("{text:?} is not base32")),
        };
        bits = (bits << 5) | value;
        have += 5;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    if out.is_empty() {
        return Err("an empty one-time code secret".into());
    }
    Ok(out)
}

/// The TOTP (RFC 6238, HMAC-SHA-1, 30 s steps) of the base32 `secret` at
/// `seconds` after the epoch, with `digits` digits.
pub fn totp(secret: &str, seconds: u64, digits: u32) -> Result<String, String> {
    let key = base32(secret)?;
    let mut mac = hmac::Hmac::<sha1::Sha1>::new_from_slice(&key).map_err(|e| e.to_string())?;
    mac.update(&(seconds / 30).to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let offset = (hash[hash.len() - 1] & 0x0f) as usize;
    let number = u32::from_be_bytes([
        hash[offset] & 0x7f,
        hash[offset + 1],
        hash[offset + 2],
        hash[offset + 3],
    ]);
    Ok(format!(
        "{:0width$}",
        number % 10u32.pow(digits),
        width = digits as usize
    ))
}

/// How a login ended.
#[derive(Debug)]
enum End {
    Connected,
    Closed(CloseReason),
    /// A question the check does not answer: the session was closed.
    Declined,
}

/// What a login showed the user, and how it ended.
#[derive(Debug)]
struct Tried {
    /// The questions that reached the user, in order.
    prompts: Vec<LoginPrompt>,
    /// The terminal's text after connecting (until `linger` ran out).
    output: String,
    end: End,
    /// How the session ended while the check watched it after connecting.
    closed_after: Option<CloseReason>,
}

impl Tried {
    /// Every question and its title, as text.
    fn questions(&self) -> Vec<String> {
        self.prompts
            .iter()
            .flat_map(|prompt| {
                // Who asks, as the app names it (#345): a jump host on
                // the way is named before the server's own title.
                let name = match prompt
                    .device
                    .as_ref()
                    .and_then(|device| device.jump_host.as_deref())
                {
                    Some(jump_host) => format!("Jump host {jump_host}: {}", prompt.name),
                    None => prompt.name.clone(),
                };
                prompt
                    .questions
                    .iter()
                    .map(move |question| format!("{name}: {}", question.text.trim()))
            })
            .collect()
    }
}

/// Opens `target` as a terminal does, trusting host keys, and gives each
/// question the user would be asked to `reply` (`None`: leave it, close the
/// session). After connecting, the output of `linger` is kept.
async fn login(
    run: &LabRun,
    manager: &SessionManager,
    target: &SshTarget,
    reply: &dyn Fn(&LoginPrompt) -> Option<Vec<String>>,
    linger: Duration,
) -> Result<Tried, String> {
    let options = OpenOptions {
        log: None,
        when_connected: None,
        login_banner: false,
        forwards: Vec::new(),
        encoding: Default::default(),
        break_sequence: None,
        forward_agent_without_asking: false,
        forward_x11_without_asking: false,
        x11_display: Default::default(),
        own_forwards: false,
        jumps: Default::default(),
        attended: false,
        of_a_job: false,
    };
    let (id, mut events) = manager.open_with(SessionTarget::Ssh(target.clone()), SIZE, options);
    let timeout = run.timeout();
    let mut tried = Tried {
        prompts: Vec::new(),
        output: String::new(),
        end: End::Connected,
        closed_after: None,
    };
    loop {
        let event = tokio::time::timeout(timeout, events.next())
            .await
            .map_err(|_| {
                format!(
                    "nothing happened for {} s; questions so far: {:?}",
                    timeout.as_secs(),
                    tried.questions()
                )
            })?
            .ok_or("the session's events ended")?;
        match event {
            SessionEvent::State(SessionState::Connected) => break,
            SessionEvent::State(SessionState::Closed(reason)) => {
                tried.end = End::Closed(reason);
                return Ok(tried);
            }
            SessionEvent::HostKey(_) => manager
                .decide_host_key(id, HostKeyDecision::TrustAndRemember)
                .map_err(|error| format!("{error:?}"))?,
            SessionEvent::Prompt(prompt) => {
                let answers = reply(&prompt);
                tried.prompts.push(prompt);
                match answers {
                    Some(answers) => manager
                        .answer(id, answers)
                        .map_err(|error| format!("{error:?}"))?,
                    None => {
                        let _ = manager.close(id);
                        tried.end = End::Declined;
                        return Ok(tried);
                    }
                }
            }
            SessionEvent::Output(bytes) => {
                events.acknowledge(bytes.len());
                tried.output.push_str(&plain(&bytes));
            }
            _ => {}
        }
    }
    let until = tokio::time::Instant::now() + linger;
    loop {
        match tokio::time::timeout_at(until, events.next()).await {
            Err(_) | Ok(None) => break,
            Ok(Some(SessionEvent::Output(bytes))) => {
                events.acknowledge(bytes.len());
                tried.output.push_str(&plain(&bytes));
            }
            Ok(Some(SessionEvent::State(SessionState::Closed(reason)))) => {
                tried.closed_after = Some(reason);
                break;
            }
            Ok(Some(_)) => {}
        }
    }
    let _ = manager.close(id);
    Ok(tried)
}

fn target(run: &LabRun, node: &LoginNode) -> Result<SshTarget, String> {
    run.profiles()
        .profile_target(&node.host_id())
        .map_err(|error| format!("no SSH target: {error}"))
}

/// Whether `prompt` asks the node's question.
fn asks(prompt: &LoginPrompt, node: &LoginNode) -> bool {
    prompt
        .questions
        .iter()
        .any(|question| question.text.to_lowercase().contains(&node.question))
}

pub async fn check(run: &LabRun, node: &LoginNode) -> Outcome {
    let result = match node.kind {
        LoginKind::PamExpired => expired(run, node).await,
        _ => one_time_code(run, node).await,
    };
    match result {
        Ok(note) => Outcome::Passed(note),
        Err(why) => Outcome::Failed(why),
    }
}

async fn one_time_code(run: &LabRun, node: &LoginNode) -> Result<String, String> {
    let manager = run.manager();
    let target = target(run, node)?;
    // The jump host's question names it as the asker (#98, #345).
    let via = node.via.as_ref().map(|via| format!("{via}.yaml"));

    // 1. The question is shown, the right code logs in.
    let right = |prompt: &LoginPrompt| {
        asks(prompt, node).then(|| {
            let code = node.code.now().unwrap_or_default();
            prompt
                .questions
                .iter()
                .map(|_| node.answer(&code))
                .collect()
        })
    };
    let tried = login(run, &manager, &target, &right, Duration::ZERO).await?;
    let shown = tried.questions();
    match &tried.end {
        End::Connected => {}
        End::Declined => {
            return Err(format!(
                "the login asked something other than {:?}: {shown:?}",
                node.question
            ))
        }
        End::Closed(reason) => {
            return Err(format!(
                "the right code did not log in ({reason}); questions shown: {shown:?}"
            ))
        }
    }
    if !tried.prompts.iter().any(|prompt| asks(prompt, node)) {
        return Err(format!(
            "the login connected without showing {:?} (questions shown: {shown:?})",
            node.question
        ));
    }
    if let Some(via) = &via {
        // Since #345 a server's own questions name who asks in `device`,
        // never in the server's words.
        let named = |prompt: &LoginPrompt| {
            prompt
                .device
                .as_ref()
                .and_then(|device| device.jump_host.as_deref())
                .is_some_and(|jump_host| jump_host.contains(via.as_str()))
        };
        if !tried.prompts.iter().any(named) {
            return Err(format!(
                "the question does not say the jump host {via} asks it: {shown:?}"
            ));
        }
    }

    // 2. A wrong code fails once, asks nothing more.
    let wrong_code = if node.code.now()? == "000000" {
        "000001"
    } else {
        "000000"
    };
    let wrong = |prompt: &LoginPrompt| {
        asks(prompt, node).then(|| {
            prompt
                .questions
                .iter()
                .map(|_| node.answer(wrong_code))
                .collect()
        })
    };
    let tried = login(run, &manager, &target, &wrong, Duration::ZERO).await?;
    match &tried.end {
        End::Closed(CloseReason::Failed(OpenError::AuthenticationFailed)) => {}
        End::Closed(CloseReason::Failed(OpenError::JumpHost { .. })) if via.is_some() => {}
        other => {
            return Err(format!(
                "a wrong code should end in a failed login, it ended {other:?}"
            ))
        }
    }
    let asked = tried.prompts.iter().filter(|p| asks(p, node)).count();
    if asked != 1 {
        return Err(format!(
            "a wrong code was asked for {asked} times, once expected: {:?}",
            tried.questions()
        ));
    }

    // 3. No lockout: the nodes lock an account at two failed logins, so
    // the right code works again only if that was the app's one attempt.
    let tried = login(run, &manager, &target, &right, Duration::ZERO).await?;
    if !matches!(tried.end, End::Connected) {
        return Err(format!(
            "after one wrong code the right one did not log in ({:?}): the app may have \
             made a second attempt and locked the account (`faillock --user {} --reset` \
             on the node unlocks it)",
            tried.end, node.username
        ));
    }

    // 4. A job leaves the host out and says which question.
    let reason = job_reason(run, &manager, node).await?;
    let said = reason.to_lowercase();
    if !said.contains(&node.question) || !said.contains("never answers") {
        return Err(format!(
            "the job's reason does not name the question {:?}: {reason}",
            node.question
        ));
    }
    Ok(format!(
        "questions shown: {shown:?}; a wrong code failed after one question, the right one \
         worked right after; the job: {reason}"
    ))
}

/// Why a job leaves the host out or fails it: its reason as the user reads
/// it.
async fn job_reason(
    run: &LabRun,
    manager: &SessionManager,
    node: &LoginNode,
) -> Result<String, String> {
    use enodix_core::job::HostState;
    let step = JobStep::Snippet {
        name: SNIPPET.into(),
        answers: Default::default(),
        carry_on: false,
    };
    match run
        .host_result(manager, node.host_id(), step, None, &run.profiles())
        .await
    {
        Ok(result) => match result.state {
            HostState::Failed { reason } => Ok(reason),
            other => Err(format!("the job ended {other:?}, not failed")),
        },
        // Left out when planned: the message says why.
        Err(why) if why.contains("skipped") => Ok(why),
        Err(why) => Err(why),
    }
}

/// Words an expired password's change request has.
const EXPIRY_WORDS: &[&str] = &[
    "expired",
    "new password",
    "current password",
    "old password",
    "change your password",
    "password change",
];

fn about_expiry(text: &str) -> bool {
    let text = text.to_lowercase();
    EXPIRY_WORDS.iter().any(|word| text.contains(word))
}

async fn expired(run: &LabRun, node: &LoginNode) -> Result<String, String> {
    let manager = run.manager();
    let target = target(run, node)?;
    // The check answers nothing: a request for a new password is the
    // user's.
    let leave = |_: &LoginPrompt| None;
    let tried = login(run, &manager, &target, &leave, Duration::from_secs(6)).await?;
    let shown = match &tried.end {
        End::Declined => {
            let questions = tried.questions();
            if !questions.iter().any(|text| about_expiry(text))
                && !tried.prompts.iter().any(|p| about_expiry(&p.instructions))
            {
                return Err(format!(
                    "the login asked a question that is not about the password's expiry: {questions:?}"
                ));
            }
            format!("a login question: {questions:?}")
        }
        End::Connected => {
            if !about_expiry(&tried.output) {
                return Err(format!(
                    "logged in with no word about the expired password; the terminal showed: {:?}",
                    tried.output
                ));
            }
            format!("in the terminal: {:?}", tried.output.trim())
        }
        End::Closed(reason) => {
            return Err(format!(
                "the login ended ({reason}) without showing that the password expired"
            ))
        }
    };

    // A job has no one to answer: it must not finish the host.
    let reason = job_reason(run, &manager, node).await?;
    Ok(format!("shown {shown}; the job: {reason}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totp_matches_the_rfc_6238_vectors() {
        // RFC 6238 appendix B, SHA-1, secret "12345678901234567890".
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        for (time, code) in [
            (59, "94287082"),
            (1111111109, "07081804"),
            (1234567890, "89005924"),
            (20000000000, "65353130"),
        ] {
            assert_eq!(totp(secret, time, 8).unwrap(), code, "{time}");
        }
        assert_eq!(totp(secret, 59, 6).unwrap(), "287082");
    }

    #[test]
    fn the_labs_secret_is_base32() {
        assert_eq!(totp(LAB_SECRET, 0, 6).unwrap().len(), 6);
        assert!(totp("not base32!", 0, 6).is_err());
    }
}
