//! The lab check of the legacy SSH nodes (#82): old OpenSSH and Dropbear
//! servers (`lab/legacy/`), each limited to one legacy set, which the lab
//! file lists under `legacy_nodes` (these are not `devices`: they have no
//! platform and no prompt to drive).
//!
//! Per node, through the lab's jump host, with the core's public API as
//! the app uses it (a host file, a credential profile,
//! `Profiles::profile_target`; the switch is the host's `legacy_crypto`):
//!
//! - switch off: the session is refused with a negotiation failure for the
//!   kind of algorithm the set is about, which lists what the node offered
//!   and says the switch would help (the text the app's failure card
//!   shows), except for the MD5-only node, where the failure says it would
//!   not;
//! - switch on: the session connects and the negotiated algorithms (the
//!   header's "Legacy crypto" mark) name the set's algorithms. Exceptions:
//!   the MD5-only node fails the same way ("even with legacy crypto on"),
//!   and the 1024-bit group exchange node, whose OpenSSH sshd (7.0 and
//!   later) never sends a group under 2048 bits and falls back to a
//!   built-in one, is expected to connect: this checks that fallback. The
//!   core's refusal of a 1024-bit group (`refused_group_size`) is kept as
//!   an accepted alternative, but no lab node is expected to produce it:
//!   `tests/group_exchange.rs` covers it in-process;
//! - MD5-only: what the core gives the app to offer the system ssh client
//!   (`unsupported_even_with_legacy_crypto`, then `system_ssh_target`).
//!   Logging in with that client in a tab is the interface's and stays a
//!   checklist item (`docs/dev/containerlab.md`).

use enodix_core::session::{
    system_ssh_target, AlgorithmKind, ClientAlgorithms, CloseReason, NegotiationFailure, OpenError,
    SessionManager, SessionTarget, SystemSshHost, SYSTEM_SSH_PROGRAM,
};
use enodix_core::workspace::HostId;
use serde::Deserialize;

use super::{Conversation, Failure, LabRun, Outcome};

/// The one legacy set a node is limited to (`lab/legacy/openssh/start.sh`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum LegacySet {
    /// `diffie-hellman-group1-sha1`, `3des-cbc`, `hmac-sha1`, an `ssh-rsa`
    /// host key.
    #[serde(rename = "group1")]
    Group1,
    /// `diffie-hellman-group-exchange-sha1` with 1024-bit moduli.
    #[serde(rename = "gex1024")]
    Gex1024,
    /// `diffie-hellman-group-exchange-sha1` with 2048-bit moduli.
    #[serde(rename = "gex2048")]
    Gex2048,
    /// An `ssh-dss` host key.
    #[serde(rename = "dss")]
    Dss,
    /// `aes128-cbc` only.
    #[serde(rename = "aes128-cbc")]
    Aes128Cbc,
    /// `hmac-md5` only: no MAC the session supports.
    #[serde(rename = "md5")]
    Md5,
}

impl LegacySet {
    /// The kind of algorithm the first negotiation failure is about.
    fn kind(self) -> AlgorithmKind {
        match self {
            Self::Group1 | Self::Gex1024 | Self::Gex2048 => AlgorithmKind::KeyExchange,
            Self::Dss => AlgorithmKind::HostKey,
            Self::Aes128Cbc => AlgorithmKind::Cipher,
            Self::Md5 => AlgorithmKind::Mac,
        }
    }

    /// The algorithms the node offers for its set (what the failure lists
    /// for [`Self::kind`]), and the session reports as legacy when it
    /// connects.
    fn algorithms(self) -> &'static [&'static str] {
        match self {
            Self::Group1 => &[
                "diffie-hellman-group1-sha1",
                "ssh-rsa",
                "3des-cbc",
                "hmac-sha1",
            ],
            Self::Gex1024 | Self::Gex2048 => &["diffie-hellman-group-exchange-sha1"],
            Self::Dss => &["ssh-dss"],
            Self::Aes128Cbc => &["aes128-cbc"],
            Self::Md5 => &["hmac-md5"],
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyFile {
    name: String,
    set: LegacySet,
    address: String,
    port: Option<u16>,
    /// Default `enodix`, the login of the lab's images.
    username: Option<String>,
    password: Option<String>,
    /// Default `ENODIX_LAB_PASSWORD`.
    password_env: Option<String>,
}

/// One legacy node of the lab file.
#[derive(Debug)]
pub struct LegacyNode {
    /// Also its host file's stem in the suite's workspace.
    pub name: String,
    pub set: LegacySet,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

impl LegacyNode {
    // `secret` is the lab file's password lookup (value, variable, default
    // variable, what is missing).
    #[allow(clippy::type_complexity)]
    pub(super) fn parse(
        file: LegacyFile,
        taken: &dyn Fn(&str) -> bool,
        secret: &dyn Fn(Option<String>, Option<String>, &str, &str) -> Result<String, String>,
    ) -> Result<LegacyNode, String> {
        let name = file.name;
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(format!(
                "legacy node name {name:?}: use letters, digits, '-' and '_' only"
            ));
        }
        if name.starts_with('_')
            || name.eq_ignore_ascii_case(super::JUMP_PROFILE)
            || name.ends_with(LEGACY_ON)
        {
            return Err(format!(
                "legacy node name {name:?} is reserved by the suite"
            ));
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
            return Err(format!(
                "legacy node {name}: bad address {:?}",
                file.address
            ));
        }
        let password = secret(
            file.password,
            file.password_env,
            super::PASSWORD_ENV,
            &format!("legacy node {name} has no password"),
        )?;
        Ok(LegacyNode {
            set: file.set,
            address: file.address,
            port: file.port.unwrap_or(22),
            username: file.username.unwrap_or_else(|| "enodix".into()),
            password,
            name,
        })
    }

    /// The host file's stem of the same node with legacy crypto on.
    pub fn legacy_host_stem(&self) -> String {
        format!("{}{LEGACY_ON}", self.name)
    }
}

/// What the host file's name of a node with the switch on ends in.
const LEGACY_ON: &str = "-legacy-on";

/// Opens the node with the switch off or on, and says how it ended.
async fn open<'a>(
    run: &LabRun,
    manager: &'a SessionManager,
    node: &LegacyNode,
    switch_on: bool,
) -> Result<Result<Conversation<'a>, Failure>, String> {
    let stem = if switch_on {
        node.legacy_host_stem()
    } else {
        node.name.clone()
    };
    let target = run
        .profiles()
        .profile_target(&HostId::new(format!("{stem}.yaml")))
        .map_err(|error| format!("no SSH target: {error}"))?;
    if target.legacy_crypto != switch_on {
        return Err(format!(
            "the target has legacy crypto {}, expected {switch_on}",
            target.legacy_crypto
        ));
    }
    Ok(Conversation::connect(
        manager,
        SessionTarget::Ssh(target),
        None,
        run.timeout(),
        &node.password,
    )
    .await)
}

fn negotiation(failure: Failure) -> Result<NegotiationFailure, String> {
    match failure {
        Failure::Closed(CloseReason::Failed(OpenError::Negotiation(failure))) => Ok(failure),
        other => Err(format!("expected a failed negotiation, got: {other}")),
    }
}

/// What the node offered for the kind of algorithm the failure is about.
fn offered_for(failure: &NegotiationFailure) -> &[String] {
    match failure.kind {
        AlgorithmKind::KeyExchange => &failure.offered.key_exchange,
        AlgorithmKind::HostKey => &failure.offered.host_key,
        AlgorithmKind::Cipher => &failure.offered.cipher,
        AlgorithmKind::Mac => &failure.offered.mac,
    }
}

pub async fn check(run: &LabRun, node: &LegacyNode) -> Outcome {
    match check_node(run, node).await {
        Ok(note) => Outcome::Passed(note),
        Err(why) => Outcome::Failed(why),
    }
}

async fn check_node(run: &LabRun, node: &LegacyNode) -> Result<String, String> {
    let set = node.set;
    // One manager for the whole check; sessions end before it does.
    let manager = run.manager();

    // The switch off.
    let failure = match open(run, &manager, node, false).await? {
        Ok(mut session) => {
            session.close().await?;
            return Err("the session connected with legacy crypto off".into());
        }
        Err(failure) => negotiation(failure)?,
    };
    if failure.kind != set.kind() {
        return Err(format!(
            "with legacy crypto off the failure is about {}, expected {}: {failure}",
            failure.kind,
            set.kind()
        ));
    }
    if failure.legacy_crypto {
        return Err(format!(
            "the failure says legacy crypto was on: {failure:?}"
        ));
    }
    let wanted = set.algorithms()[0];
    if !offered_for(&failure).iter().any(|name| name == wanted) {
        return Err(format!(
            "the node should offer {wanted} (a {} algorithm), the failure lists {:?}",
            failure.kind,
            offered_for(&failure)
        ));
    }
    let message = OpenError::Negotiation(failure.clone()).to_string();
    if set == LegacySet::Md5 {
        if failure.legacy_crypto_would_help() {
            return Err(format!("the failure says the switch would help: {message}"));
        }
        if !message.contains("legacy crypto would not help") {
            return Err(format!(
                "the failure does not say it would not help: {message}"
            ));
        }
    } else {
        if !failure.legacy_crypto_would_help() {
            return Err(format!(
                "the failure says the switch would not help: {message}"
            ));
        }
        if !message.contains("turning on legacy crypto") {
            return Err(format!(
                "the failure does not point to the switch: {message}"
            ));
        }
    }

    // The switch on.
    match set {
        LegacySet::Md5 => md5_with_the_switch_on(run, &manager, node, &message).await,
        LegacySet::Gex1024 => gex1024_with_the_switch_on(run, &manager, node).await,
        _ => connects_with_the_switch_on(run, &manager, node).await,
    }
}

async fn connects_with_the_switch_on(
    run: &LabRun,
    manager: &SessionManager,
    node: &LegacyNode,
) -> Result<String, String> {
    let mut session = open(run, manager, node, true)
        .await?
        .map_err(|failure| format!("with legacy crypto on, did not connect: {failure}"))?;
    let hops = session.algorithms.len();
    let used = session
        .algorithms
        .last()
        .cloned()
        .ok_or("the session reported no algorithms")?;
    session.close().await?;
    for name in node.set.algorithms() {
        if !used.legacy.iter().any(|legacy| legacy == name) {
            return Err(format!(
                "the session should report {name} as legacy, it reports {:?} ({used:?}, {hops} connection(s))",
                used.legacy
            ));
        }
    }
    Ok(format!(
        "refused with legacy crypto off, connected with it on: {}, {}, {}, {}; legacy: {}",
        used.key_exchange,
        used.host_key,
        used.cipher,
        used.mac,
        used.legacy.join(" ")
    ))
}

/// A node whose moduli are all 1024 bits: OpenSSH 7.x clamps the group
/// size to at least 2048 and, with no modulus in the client's range,
/// falls back to a built-in group, so the expected outcome is a connection
/// (this checks the fallback). A refusal for the 1024-bit group, which the
/// core's own tests cover, is accepted too; the note says which happened.
async fn gex1024_with_the_switch_on(
    run: &LabRun,
    manager: &SessionManager,
    node: &LegacyNode,
) -> Result<String, String> {
    match open(run, manager, node, true).await? {
        Ok(mut session) => {
            let used = session.algorithms.last().cloned();
            session.close().await?;
            let used = used.ok_or("the session reported no algorithms")?;
            if !used
                .legacy
                .iter()
                .any(|name| name == "diffie-hellman-group-exchange-sha1")
            {
                return Err(format!("connected, but not by group exchange: {used:?}"));
            }
            Ok("refused with legacy crypto off; with it on the node sent a group the session takes (its sshd falls back to a built-in group when no modulus is in the range asked for)".into())
        }
        Err(failure) => {
            let failure = negotiation(failure)?;
            let message = OpenError::Negotiation(failure.clone()).to_string();
            if failure.refused_group_size != Some(1024) {
                return Err(format!(
                    "expected the 1024-bit group to be refused, got {:?}: {message}",
                    failure.refused_group_size
                ));
            }
            if failure.legacy_crypto_would_help()
                || !message.contains("1024-bit")
                || !message.contains("even with legacy crypto on")
            {
                return Err(format!(
                    "the failure should name the 1024-bit group and say legacy crypto does not help: {message}"
                ));
            }
            Ok("refused with legacy crypto off; with it on the 1024-bit group was refused as too small".into())
        }
    }
}

async fn md5_with_the_switch_on(
    run: &LabRun,
    manager: &SessionManager,
    node: &LegacyNode,
    off_message: &str,
) -> Result<String, String> {
    let failure = match open(run, manager, node, true).await? {
        Ok(mut session) => {
            session.close().await?;
            return Err(
                "the session connected with legacy crypto on (hmac-md5 is unsupported)".into(),
            );
        }
        Err(failure) => negotiation(failure)?,
    };
    let message = OpenError::Negotiation(failure.clone()).to_string();
    if failure.kind != AlgorithmKind::Mac
        || !failure.legacy_crypto
        || failure.legacy_crypto_would_help()
        || !message.contains("even with legacy crypto on")
    {
        return Err(format!(
            "unexpected failure with legacy crypto on: {message}"
        ));
    }

    // What the app offers instead: the system ssh client.
    let kind = failure.unsupported_even_with_legacy_crypto();
    if kind != Some(AlgorithmKind::Mac) {
        return Err(format!(
            "the core should say a MAC is unsupported even with the switch on, it says {kind:?} ({off_message})"
        ));
    }
    let host = system_ssh_host(run, node)?;
    let target = system_ssh_target(None, &host, None, Vec::new(), &ClientAlgorithms::default());
    let tail = [
        "-p".to_owned(),
        node.port.to_string(),
        "-l".to_owned(),
        node.username.clone(),
        "--".to_owned(),
        node.address.clone(),
    ];
    if target.program != SYSTEM_SSH_PROGRAM || !target.args.ends_with(&tail) {
        return Err(format!("unexpected system ssh command: {target:?}"));
    }
    Ok("hmac-md5 refused either way; the core offers the system ssh client".into())
}

/// The host as the app hands it to the system ssh client: through the
/// profiles when the node is reached directly. The client skips jump
/// hosts, so the core refuses a host behind one; the lab's nodes sit
/// behind the containerlab server, and are described as the client would
/// reach them from there.
fn system_ssh_host(run: &LabRun, node: &LegacyNode) -> Result<SystemSshHost, String> {
    let direct = SystemSshHost {
        host: node.address.clone(),
        port: node.port,
        username: Some(node.username.clone()),
    };
    let id = HostId::new(format!("{}.yaml", node.name));
    match run.profiles().system_ssh_host(&id) {
        Ok(host) if host == direct => Ok(host),
        Ok(host) => Err(format!(
            "the system ssh host is {host:?}, expected {direct:?}"
        )),
        Err(error) if run.lab.jump_host.is_some() => {
            let text = error.to_string();
            if text.contains("jump host") {
                Ok(direct)
            } else {
                Err(format!("unexpected refusal of the system ssh host: {text}"))
            }
        }
        Err(error) => Err(format!("no system ssh host: {error}")),
    }
}
