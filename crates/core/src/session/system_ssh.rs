//! The way out for a device the SSH library cannot negotiate with (#27):
//! the system's own OpenSSH client, run in a local pseudo terminal.
//!
//! This is not an SSH session of enodix. It does not apply the host's other
//! settings or log in with the app's credentials; the user types the
//! password in the terminal. It exists because MD5, RC4, Blowfish and SSH-1
//! are broken and the project neither implements nor forks them, so the one
//! honest option for a device that offers nothing else is a client that is
//! somebody else's to maintain, chosen on purpose and plainly marked as
//! insecure.
//!
//! The host key is the app's to check (#129). The client reads no
//! configuration file (`-F none`: nothing there can add a source of trust)
//! and is given a known-hosts file written for this session alone, in a
//! new folder only the user can open: the keys the app trusts for the host,
//! the authorities that vouch for it and the keys revoked for it, with
//! strict checking. The folder is removed when the session ends. When the
//! app trusts nothing for the host, the client is first run to fetch the
//! device's key into a file of its own (no login tried, no agent, no
//! identity), and the user is asked about that key as for the app's own
//! SSH sessions; the session's client then accepts only what the user said
//! yes to. A key that cannot be fetched leaves the file without one, so the
//! client refuses the device and says why.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use russh::keys::PublicKey;

use super::local;
use super::{
    CloseReason, HostKeyDecision, HostKeyQuestion, Link, LocalTarget, OpenError, QuestionId,
};
use crate::known_hosts::{HostKey, KnownHosts};

/// The OpenSSH client's name; a path works too.
pub const SYSTEM_SSH_PROGRAM: &str = "ssh";

/// What the interface says next to a session started this way.
pub const SYSTEM_SSH_WARNING: &str =
    "Insecure: the system's ssh client with outdated algorithms. The app checks the host key; what its terminal shows is logged.";

/// The outdated algorithms the client is told it may use: the option, the
/// `ssh -Q` query that lists what the client knows for it, and the wanted
/// algorithms (`+` adds to the client's own list). OpenSSH refuses a whole
/// option, and exits before connecting, when it names one algorithm the
/// client no longer knows (Blowfish, RC4, CAST, DSA), so only what the
/// client lists is passed. `PubkeyAcceptedKeyTypes` is the name every
/// version takes (newer ones accept it as an alias of
/// `PubkeyAcceptedAlgorithms`, which versions before 8.5 lack); both option
/// kinds of key are listed by `-Q key`.
const LEGACY_OPTIONS: &[(&str, &str, &str)] = &[
    (
        "KexAlgorithms",
        "kex",
        "diffie-hellman-group1-sha1,diffie-hellman-group14-sha1,diffie-hellman-group-exchange-sha1",
    ),
    ("HostKeyAlgorithms", "key", "ssh-rsa,ssh-dss"),
    ("PubkeyAcceptedKeyTypes", "key", "ssh-rsa"),
    (
        "Ciphers",
        "cipher",
        "aes128-cbc,aes192-cbc,aes256-cbc,3des-cbc,blowfish-cbc,cast128-cbc,arcfour,arcfour128,arcfour256",
    ),
    (
        "MACs",
        "mac",
        "hmac-sha1,hmac-sha1-96,hmac-md5,hmac-md5-96,hmac-ripemd160",
    ),
];

/// What the installed client says it knows: the text of `ssh -Q cipher`,
/// `mac`, `kex` and `key`, one algorithm per line. `None` for what could not
/// be asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientAlgorithms {
    pub cipher: Option<String>,
    pub mac: Option<String>,
    pub kex: Option<String>,
    pub key: Option<String>,
}

impl ClientAlgorithms {
    fn known(&self, query: &str) -> Option<&str> {
        match query {
            "cipher" => self.cipher.as_deref(),
            "mac" => self.mac.as_deref(),
            "kex" => self.kex.as_deref(),
            _ => self.key.as_deref(),
        }
    }
}

/// The wanted algorithms (comma separated) that `known` (one per line, the
/// client's answer to `-Q`) lists, as the value of a `+` option. `None` when
/// nothing of them remains.
pub fn filter_known_algorithms(wanted: &str, known: &str) -> Option<String> {
    let kept: Vec<&str> = wanted
        .split(',')
        .filter(|name| known.lines().any(|line| line.trim() == *name))
        .collect();
    (!kept.is_empty()).then(|| format!("+{}", kept.join(",")))
}

/// The `-o` options (name, value) that name only what the client knows. An
/// option with nothing left, or whose list could not be asked, is left out.
pub fn legacy_options(client: &ClientAlgorithms) -> Vec<(&'static str, String)> {
    LEGACY_OPTIONS
        .iter()
        .filter_map(|(option, query, wanted)| {
            let value = filter_known_algorithms(wanted, client.known(query)?)?;
            Some((*option, value))
        })
        .collect()
}

/// Asks the client (`program`, else [`SYSTEM_SSH_PROGRAM`]) what it knows,
/// on a blocking thread, with a time limit. A client that cannot be run or
/// answers badly gives `None` for that list, so no legacy option is used
/// and the client's own message shows.
pub async fn ask_client_algorithms(program: Option<&str>) -> ClientAlgorithms {
    let program = program.unwrap_or(SYSTEM_SSH_PROGRAM).to_owned();
    let asking = tokio::task::spawn_blocking(move || ClientAlgorithms {
        cipher: query(&program, "cipher"),
        mac: query(&program, "mac"),
        kex: query(&program, "kex"),
        key: query(&program, "key"),
    });
    match tokio::time::timeout(std::time::Duration::from_secs(10), asking).await {
        Ok(Ok(answers)) => answers,
        _ => ClientAlgorithms::default(),
    }
}

fn query(program: &str, what: &str) -> Option<String> {
    let mut command = std::process::Command::new(program);
    command
        .args(["-Q", what])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window flashing up.
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

/// A device to reach with the system's ssh client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSshHost {
    pub host: String,
    pub port: u16,
    /// `None`: the client's own choice, the user name of this computer (it
    /// reads no configuration file).
    pub username: Option<String>,
}

/// The system's ssh client for one device, as a session runs it
/// ([`super::SessionTarget::SystemSsh`]): the client, the host, and where
/// and how the client starts. Made by [`system_ssh_target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSshTarget {
    /// The client: [`SYSTEM_SSH_PROGRAM`] unless the user points at another
    /// (`plink` takes other options and is not covered).
    pub program: String,
    pub host: SystemSshHost,
    /// Where the client starts (`None`: where the app was started).
    pub folder: Option<PathBuf>,
    /// Variables added to the client's environment.
    pub environment: Vec<(String, String)>,
    /// What the client said it knows ([`ask_client_algorithms`]).
    pub client: ClientAlgorithms,
}

/// The system's ssh client for `host`, with the outdated algorithms
/// allowed and the host key checked against the app's (see the module's
/// documentation). `program` is [`SYSTEM_SSH_PROGRAM`] unless the user
/// points at another client. `client` is what [`ask_client_algorithms`]
/// found.
pub fn system_ssh_target(
    program: Option<&str>,
    host: &SystemSshHost,
    folder: Option<PathBuf>,
    environment: Vec<(String, String)>,
    client: &ClientAlgorithms,
) -> SystemSshTarget {
    SystemSshTarget {
        program: program.unwrap_or(SYSTEM_SSH_PROGRAM).into(),
        host: host.clone(),
        folder,
        environment,
        client: client.clone(),
    }
}

/// The name the client looks the device up by in the known-hosts files
/// (`HostKeyAlias`), whatever its port: the host's name or address in lower
/// case. `None` for a name the file would read as something else, or that
/// the client would take apart (anything but letters, digits, `.`, `-`,
/// `_` and `:`).
pub fn host_key_alias(host: &str) -> Option<String> {
    let host = host.trim().to_ascii_lowercase();
    let plain = !host.is_empty()
        && !host.starts_with('-')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'));
    plain.then_some(host)
}

impl SystemSshTarget {
    /// The command for the session: the client with the outdated
    /// algorithms allowed, checking the host key strictly against
    /// `known_hosts` (a file in the client's own format, its only source of
    /// trust) and reading no configuration file. `known_hosts` must not
    /// hold `"` or `%` (the client would read them as quoting or tokens).
    /// `None` when the host's name cannot be an alias ([`host_key_alias`]).
    pub fn command(&self, known_hosts: &Path) -> Option<LocalTarget> {
        let file = option_path(known_hosts);
        let mut args = self.start()?;
        for (option, value) in [
            ("StrictHostKeyChecking", "yes"),
            ("UserKnownHostsFile", file.as_str()),
            ("GlobalKnownHostsFile", file.as_str()),
            ("CheckHostIP", "no"),
            ("UpdateHostKeys", "no"),
        ] {
            push_option(&mut args, option, value);
        }
        Some(self.finish(args))
    }

    /// The command that only fetches the device's host key: it writes the
    /// key it is shown into `folder`'s file [`SCANNED_FILE`] (which must
    /// exist, empty) and tries no login. No password or question is asked,
    /// no agent or identity is used (the identity named is a file in
    /// `folder` that does not exist), and nothing is opened on the device.
    /// `None` as for [`Self::command`].
    pub fn scan_command(&self, folder: &Path) -> Option<LocalTarget> {
        let scanned = option_path(&folder.join(SCANNED_FILE));
        let identity = option_path(&folder.join(NO_IDENTITY_FILE));
        let mut args = self.start()?;
        // `IdentityAgent` is newer than some clients (7.3): an older one
        // skips it rather than refusing the whole command.
        push_option(&mut args, "IgnoreUnknown", "IdentityAgent");
        for (option, value) in [
            ("StrictHostKeyChecking", "no"),
            ("UserKnownHostsFile", scanned.as_str()),
            ("GlobalKnownHostsFile", scanned.as_str()),
            ("CheckHostIP", "no"),
            ("UpdateHostKeys", "no"),
            ("HashKnownHosts", "no"),
            ("BatchMode", "yes"),
            ("PasswordAuthentication", "no"),
            ("KbdInteractiveAuthentication", "no"),
            ("PubkeyAuthentication", "no"),
            ("IdentitiesOnly", "yes"),
            ("IdentityFile", identity.as_str()),
            ("IdentityAgent", "none"),
            ("ConnectTimeout", "10"),
            ("LogLevel", "ERROR"),
        ] {
            push_option(&mut args, option, value);
        }
        // No terminal, no shell, no command.
        args.push("-T".into());
        args.push("-N".into());
        Some(self.finish(args))
    }

    /// The arguments both commands start with.
    fn start(&self) -> Option<Vec<String>> {
        let alias = host_key_alias(&self.host.host)?;
        let mut args = vec!["-F".to_owned(), "none".to_owned()];
        for (option, value) in legacy_options(&self.client) {
            push_option(&mut args, option, &value);
        }
        push_option(&mut args, "HostKeyAlias", &alias);
        Some(args)
    }

    /// The port, user and host after `args`, as the command to run.
    fn finish(&self, mut args: Vec<String>) -> LocalTarget {
        args.push("-p".into());
        args.push(self.host.port.to_string());
        if let Some(username) = self
            .host
            .username
            .as_deref()
            .filter(|name| !name.is_empty())
        {
            args.push("-l".into());
            args.push(username.into());
        }
        // `--` so that a host name never reads as an option.
        args.push("--".into());
        args.push(self.host.host.clone());
        LocalTarget {
            program: self.program.clone(),
            args,
            folder: self.folder.clone(),
            environment: self.environment.clone(),
        }
    }
}

fn push_option(args: &mut Vec<String>, option: &str, value: &str) {
    args.push("-o".into());
    args.push(format!("{option}={value}"));
}

/// A path as the value of a `-o` option, with `/` for `\` on Windows (the
/// client reads a backslash before some characters as an escape). In
/// double quotes only when it has whitespace, which would end the value:
/// a quote that is not needed is best not sent, as the MSYS build of the
/// client (Git's) refuses `\"` on a Windows command line where the
/// argument has no space ("invalid quotes").
fn option_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    };
    if text.chars().any(char::is_whitespace) {
        format!("\"{text}\"")
    } else {
        text
    }
}

/// The file in the private folder the client writes the fetched key into.
pub const SCANNED_FILE: &str = "scanned_host_key";

/// The identity the fetching client is pointed at: never created.
const NO_IDENTITY_FILE: &str = "no_identity";

/// The session's known-hosts file in the private folder.
const KNOWN_HOSTS_FILE: &str = "known_hosts";

/// The prefix of the private folder's name, in the system's temporary
/// folder.
pub const PRIVATE_FOLDER_PREFIX: &str = "enodix-ssh-";

/// How long fetching the key may take in all, and how often the file is
/// looked at meanwhile.
const SCAN_LIMIT: Duration = Duration::from_secs(30);
const SCAN_POLL: Duration = Duration::from_millis(50);

/// The session's private folder: made new, readable by the user alone
/// (`0700` on Unix; on Windows the user's own temporary folder, which
/// others cannot open), and removed with everything in it when dropped.
struct PrivateFolder(PathBuf);

impl PrivateFolder {
    fn create() -> io::Result<Self> {
        let path =
            std::env::temp_dir().join(format!("{PRIVATE_FOLDER_PREFIX}{}", uuid::Uuid::new_v4()));
        let text = path.to_string_lossy();
        if text.contains(['"', '%']) {
            return Err(io::Error::other(format!(
                "the temporary folder {text} has a \" or % in its name, which the client would misread"
            )));
        }
        // Changed on Unix only.
        #[allow(unused_mut)]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        // `create`, not `create_all`: the folder must be new.
        builder.create(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// Writes a new file `name` in the folder (`0600` on Unix).
    fn write(&self, name: &str, text: &str) -> io::Result<PathBuf> {
        use std::io::Write;
        let path = self.0.join(name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&path)?.write_all(text.as_bytes())?;
        Ok(path)
    }
}

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs one session of the system's ssh client over `link` until it ends:
/// the host key settled with the app's known hosts first, then the client
/// in a pseudo terminal.
pub(super) async fn run(
    target: SystemSshTarget,
    known_hosts: KnownHosts,
    link: &mut Link,
) -> CloseReason {
    let (folder, command) = match prepare(&target, &known_hosts, link).await {
        Ok(prepared) => prepared,
        Err(reason) => return reason,
    };
    let reason = local::run(command, link).await;
    // The client has ended (`local::run` waits for it): the file goes.
    drop(folder);
    reason
}

/// The private folder holding the session's known-hosts file, and the
/// command that uses it; or why the session ends before the client starts.
async fn prepare(
    target: &SystemSshTarget,
    known_hosts: &KnownHosts,
    link: &mut Link,
) -> Result<(PrivateFolder, LocalTarget), CloseReason> {
    let failed = |reason: String| CloseReason::Failed(OpenError::KnownHosts(reason));
    let host = &target.host;
    let Some(alias) = host_key_alias(&host.host) else {
        return Err(failed(format!(
            "the system's ssh client cannot be given the host keys of \"{}\": only letters, digits, '.', '-', '_' and ':' can name a host for it",
            host.host
        )));
    };
    let read = |error: crate::known_hosts::KnownHostsError| failed(error.to_string());
    let mut trusted = known_hosts.trusted(&host.host, host.port).map_err(read)?;
    let authorities = known_hosts
        .vouching_authorities(&host.host, host.port)
        .map_err(read)?;
    let revoked = known_hosts.revoked(&host.host, host.port).map_err(read)?;
    let revoked_message = || {
        failed(format!(
            "the host key of {}:{} is revoked in the known hosts (@revoked); the connection was refused",
            host.host, host.port
        ))
    };
    let unknown = trusted.is_empty() && authorities.is_empty();
    if unknown
        && !known_hosts
            .revoked_remembered(&host.host, host.port)
            .map_err(read)?
            .is_empty()
    {
        // The one key remembered is revoked: not a host to trust anew.
        return Err(revoked_message());
    }
    let folder = PrivateFolder::create().map_err(|error| {
        failed(format!(
            "cannot make a private folder for the host keys of the system's ssh client: {error}"
        ))
    })?;

    if unknown {
        let (_prompter, mut asker, replies) = link.askers();
        let scanned = tokio::select! {
            scanned = scan(target, &folder) => scanned,
            () = link.close_requested(&replies) => return Err(CloseReason::ClosedLocally),
        };
        // Nothing fetched: the file stays without a key for the host, and
        // the client refuses it with its own words (it could not connect,
        // or could not agree on algorithms).
        if let Some(key) = scanned {
            if revoked
                .iter()
                .any(|revoked| revoked.key_data() == key.key_data())
            {
                return Err(revoked_message());
            }
            let question = HostKeyQuestion {
                id: QuestionId::default(),
                host: host.host.clone(),
                port: host.port,
                key: HostKey::of(&key),
                stored: Vec::new(),
                certificate: None,
                moved: None,
            };
            let decision = tokio::select! {
                decision = asker.ask(question) => decision,
                () = link.close_requested(&replies) => return Err(CloseReason::ClosedLocally),
            };
            match decision {
                Some(HostKeyDecision::TrustAndRemember) => {
                    known_hosts
                        .remember(&host.host, host.port, &key)
                        .map_err(|error| failed(error.to_string()))?;
                }
                Some(HostKeyDecision::TrustOnce) => {}
                Some(HostKeyDecision::Cancel) | None => {
                    return Err(CloseReason::Failed(OpenError::HostKeyNotTrusted))
                }
            }
            trusted.push(key);
        }
    }

    let mut text = String::new();
    let mut add = |marker: &str, key: &PublicKey| -> Result<(), CloseReason> {
        let key = key
            .to_openssh()
            .map_err(|error| failed(format!("cannot write a host key: {error}")))?;
        text.push_str(&format!("{marker}{alias} {key}\n"));
        Ok(())
    };
    for key in &trusted {
        add("", key)?;
    }
    for key in &authorities {
        add("@cert-authority ", key)?;
    }
    for key in &revoked {
        add("@revoked ", key)?;
    }
    let file = folder.write(KNOWN_HOSTS_FILE, &text).map_err(|error| {
        failed(format!(
            "cannot write the host keys for the system's ssh client: {error}"
        ))
    })?;
    let command = target.command(&file).expect("the alias was checked above");
    Ok((folder, command))
}

/// Runs the client to fetch the device's host key ([`SystemSshTarget::
/// scan_command`]); `None` if it got none (the device could not be
/// reached, or no algorithms agreed) within [`SCAN_LIMIT`]. The client is
/// stopped as soon as the key is in the file, and when this is dropped.
async fn scan(target: &SystemSshTarget, folder: &PrivateFolder) -> Option<PublicKey> {
    let scanned = folder.write(SCANNED_FILE, "").ok()?;
    let command = target.scan_command(folder.path())?;
    let mut process = std::process::Command::new(&command.program);
    process
        .args(&command.args)
        .envs(
            command
                .environment
                .iter()
                .map(|(name, value)| (name, value)),
        )
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window flashing up.
        process.creation_flags(0x0800_0000);
    }
    let mut child = Stopped(process.spawn().ok()?);
    let deadline = Instant::now() + SCAN_LIMIT;
    loop {
        if let Some(key) = scanned_key(&scanned) {
            return Some(key);
        }
        match child.0.try_wait() {
            Ok(None) if Instant::now() < deadline => {}
            Ok(Some(_)) => return scanned_key(&scanned),
            _ => return None,
        }
        tokio::time::sleep(SCAN_POLL).await;
    }
}

/// The first whole entry in the client's known-hosts file `file`: a host
/// name, then the key.
fn scanned_key(file: &Path) -> Option<PublicKey> {
    let text = fs::read_to_string(file).ok()?;
    text.split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .filter(|line| !line.trim_start().starts_with(['#', '@']))
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            let _name = fields.next()?;
            let (algorithm, key) = (fields.next()?, fields.next()?);
            format!("{algorithm} {key}").parse::<PublicKey>().ok()
        })
}

/// A client process that is ended when this is dropped.
struct Stopped(std::process::Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
