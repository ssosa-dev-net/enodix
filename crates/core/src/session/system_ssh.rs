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
//!
//! A host behind jump hosts is reached through a tunnel the app opens
//! (#129): the app connects the jump hosts with its own SSH library (each
//! hop's host key checked against the app's list, its credential profile,
//! its questions asked over the pane), and for each run of the client
//! listens on one new loopback port that takes one connection, carried
//! from the last jump host to the device. The client connects there, and
//! looks the key up by the device's name (`HostKeyAlias`), never by the
//! loopback address. Any local process could connect to that port in the
//! moment between listening and the client's connection; it would get a
//! connection to the device's SSH port (the device's own login still
//! applies) and the tab's client would then be refused.

use std::fs;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use russh::keys::PublicKey;
use tokio::net::TcpListener;

use super::algorithms::{for_system_ssh, AlgorithmKind};
use super::local;
use super::ssh::{open_jump_chain, JumpConnections};
use super::{
    AgentKeyChoice, CloseReason, HostKeyDecision, HostKeyQuestion, JumpHost, Link, LocalTarget,
    OpenError, QuestionId, Unread, UnreadLimits,
};
use crate::known_hosts::{HostKey, KnownHosts};

/// The OpenSSH client's name; a path works too.
pub const SYSTEM_SSH_PROGRAM: &str = "ssh";

/// What the interface says next to a session started this way.
pub const SYSTEM_SSH_WARNING: &str =
    "Insecure: the system's ssh client with outdated algorithms. The app checks the host key, and logs the session when the host's logging is on, as any other.";

/// The options that tell the client which outdated algorithms it may use,
/// and the `ssh -Q` query that lists what the client knows for each; the
/// algorithms are those of the core's one table ([`for_system_ssh`], #496;
/// `+` adds to the client's own list). OpenSSH refuses a whole
/// option, and exits before connecting, when it names one algorithm the
/// client no longer knows (Blowfish, RC4, CAST, DSA), so only what the
/// client lists is passed. `PubkeyAcceptedKeyTypes` is the name every
/// version takes (newer ones accept it as an alias of
/// `PubkeyAcceptedAlgorithms`, which versions before 8.5 lack); both option
/// kinds of key are listed by `-Q key`. It is about the user's own key, not
/// a kind the two sides agree on: RSA with SHA-1 only.
const LEGACY_OPTIONS: &[(&str, &str, Option<AlgorithmKind>)] = &[
    ("KexAlgorithms", "kex", Some(AlgorithmKind::KeyExchange)),
    ("HostKeyAlgorithms", "key", Some(AlgorithmKind::HostKey)),
    ("PubkeyAcceptedKeyTypes", "key", None),
    ("Ciphers", "cipher", Some(AlgorithmKind::Cipher)),
    ("MACs", "mac", Some(AlgorithmKind::Mac)),
];

/// What the installed client says it knows: the text of `ssh -Q cipher`,
/// `mac`, `kex` and `key`, one algorithm per line. `None` for what could not
/// be asked, and then `unasked` says why.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientAlgorithms {
    pub cipher: Option<String>,
    pub mac: Option<String>,
    pub kex: Option<String>,
    pub key: Option<String>,
    /// Why a list is missing, in plain words (`ssh -Q kex did not answer
    /// within 30 s`), when [`ask_client_algorithms`] could not get one;
    /// the tab says so before the client starts (#408). `None` when
    /// nothing was asked or everything was answered.
    pub unasked: Option<String>,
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
        .filter_map(|(option, query, kind)| {
            let wanted = kind.map_or_else(
                || "ssh-rsa".to_owned(),
                |kind| for_system_ssh(kind).join(","),
            );
            let value = filter_known_algorithms(&wanted, client.known(query)?)?;
            Some((*option, value))
        })
        .collect()
}

/// How long each `ssh -Q` may take when the client's answers are not
/// known yet (#408). The first start of a client can be slow (an antivirus
/// scanning it, a cold disk): 10 s was not always enough on a loaded
/// machine. Once answered, the answers are kept for the run, so only the
/// first tab (or the first after the client changed) waits.
pub const QUERY_LIMIT: Duration = Duration::from_secs(30);

/// The answers of each client asked in this run, by its full path, with
/// what the file looked like when it answered.
type Answers = std::collections::HashMap<PathBuf, (ClientFile, ClientAlgorithms)>;

static ANSWERS: std::sync::Mutex<Option<Answers>> = std::sync::Mutex::new(None);

/// The client's file as last seen: a client replaced in place (an upgrade)
/// has another size or time, and is asked again.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ClientFile {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

impl ClientFile {
    fn of(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
}

/// Asks the client (`program`, else [`SYSTEM_SSH_PROGRAM`]) what it knows,
/// within [`QUERY_LIMIT`]: see [`ask_client_algorithms_within`].
pub async fn ask_client_algorithms(program: Option<&str>) -> ClientAlgorithms {
    ask_client_algorithms_within(program, QUERY_LIMIT).await
}

/// Asks the client (`program`, else [`SYSTEM_SSH_PROGRAM`], found as
/// [`find_program`] finds it) what it knows: the four questions side by
/// side, each given `limit` (one after the other under one limit, the four
/// starts did not always fit on a busy machine, #382), and a question not
/// answered in time ends its client. A list that could not be asked is
/// `None`, so no legacy option is used for it, and `unasked` says why.
///
/// A whole answer is kept for the rest of the run, by the client's full
/// path and its file's size and time (#408): the next tab does not wait
/// for it, and a client found elsewhere on the `PATH`, or replaced in
/// place, is asked anew. An answer with a list missing is not kept, so the
/// next tab asks again.
pub async fn ask_client_algorithms_within(
    program: Option<&str>,
    limit: Duration,
) -> ClientAlgorithms {
    let program = program.unwrap_or(SYSTEM_SSH_PROGRAM);
    let Some(path) = find_program(program) else {
        return ClientAlgorithms {
            unasked: Some(format!("\"{program}\" is in no folder of the PATH")),
            ..ClientAlgorithms::default()
        };
    };
    let file = ClientFile::of(&path);
    if let Some(answer) = kept_answer(&path, file.as_ref()) {
        return answer;
    }
    let ask = |what: &'static str| query(&path, what, limit);
    let (cipher, mac, kex, key) = tokio::join!(ask("cipher"), ask("mac"), ask("kex"), ask("key"));
    let reasons: Vec<String> = [&cipher, &mac, &kex, &key]
        .into_iter()
        .filter_map(|answer| answer.as_ref().err().cloned())
        .collect();
    let answer = ClientAlgorithms {
        cipher: cipher.ok(),
        mac: mac.ok(),
        kex: kex.ok(),
        key: key.ok(),
        unasked: (!reasons.is_empty()).then(|| reasons.join("; ")),
    };
    // Kept only whole, and only if the file is still the one that answered.
    if let Some(file) =
        file.filter(|file| answer.unasked.is_none() && ClientFile::of(&path).as_ref() == Some(file))
    {
        ANSWERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_or_insert_with(Answers::new)
            .insert(path, (file, answer.clone()));
    }
    answer
}

/// The answer kept for the client (`program`, else
/// [`SYSTEM_SSH_PROGRAM`]) by an earlier [`ask_client_algorithms`] of this
/// run, if its file is still the one that gave it: asking it again would
/// not run the client. `None` when it would.
pub fn kept_client_algorithms(program: Option<&str>) -> Option<ClientAlgorithms> {
    let path = find_program(program.unwrap_or(SYSTEM_SSH_PROGRAM))?;
    let file = ClientFile::of(&path);
    kept_answer(&path, file.as_ref())
}

/// The answer kept for the client at `path`, if `file` is what it looked
/// like when it gave it.
fn kept_answer(path: &Path, file: Option<&ClientFile>) -> Option<ClientAlgorithms> {
    let file = file?;
    let answers = ANSWERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (seen, answer) = answers.as_ref()?.get(path)?;
    (seen == file).then(|| answer.clone())
}

/// `ssh -Q what` of the client at `program`: its list, or why there is
/// none. The client is ended if it has not answered within `limit`.
async fn query(program: &Path, what: &str, limit: Duration) -> Result<String, String> {
    let asked = format!("ssh -Q {what}");
    let mut command = tokio::process::Command::new(program);
    command
        .args(["-Q", what])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // No console window flashing up.
        command.creation_flags(0x0800_0000);
    }
    let output = match tokio::time::timeout(limit, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(format!("{asked} could not be started: {error}")),
        Err(_) => {
            return Err(format!(
                "{asked} did not answer within {} s",
                limit.as_secs_f32()
            ))
        }
    };
    if !output.status.success() {
        return Err(format!("{asked} failed ({})", output.status));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text.trim().is_empty() {
        return Err(format!("{asked} listed nothing"));
    }
    Ok(text)
}

/// A device to reach with the system's ssh client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSshHost {
    pub host: String,
    pub port: u16,
    /// `None`: the client's own choice, the user name of this computer (it
    /// reads no configuration file).
    pub username: Option<String>,
    /// The key file of the host's credential profile, if it logs in with
    /// one: the only identity the client then offers (`-i`, with
    /// `IdentitiesOnly`). `None`: the client's default identities
    /// (`~/.ssh/id_*`) and the agent.
    pub identity_file: Option<PathBuf>,
    /// The agent key the host's credential profile names, if it logs in
    /// with the SSH agent and names one (#262): the session writes its
    /// public half into [`AGENT_KEY_FILE`] and gives it with `-i`, so that
    /// the client asks the agent for that key first, and for no other key
    /// (`IdentitiesOnly`) when the profile says "only this key".
    pub agent_key: Option<AgentKeyChoice>,
    /// The jump hosts the host is reached through, if any: the app
    /// connects them and the client goes through a tunnel to the device
    /// (see the module's documentation).
    pub jumps: Option<SystemSshJumps>,
}

/// The jump hosts a [`SystemSshHost`] is reached through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSshJumps {
    /// In the order they are connected, each logging in with its own
    /// profile (as [`crate::credentials::Profiles::jump_hosts`] gives
    /// them).
    pub jump_hosts: Vec<JumpHost>,
    /// How long the last jump host may take to reach the device (the
    /// device's connect timeout).
    pub connect_timeout: Duration,
    /// The proxy the first jump host is reached through (#127), if any.
    pub proxy: Option<super::Proxy>,
}

/// The system's ssh client for one device, as a session runs it
/// ([`super::SessionTarget::SystemSsh`]): the client, the host, and how
/// the client starts. Made by [`system_ssh_target`]. The client starts in
/// the session's private folder, so that the files it is given are named
/// without a path (see [`SystemSshTarget::command`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSshTarget {
    /// The client: [`SYSTEM_SSH_PROGRAM`] unless the user points at another
    /// (`plink` takes other options and is not covered).
    pub program: String,
    /// The host, its name trimmed.
    pub host: SystemSshHost,
    /// Variables added to the client's environment.
    pub environment: Vec<(String, String)>,
    /// What the client said it knows ([`ask_client_algorithms`]). `None`:
    /// the session asks it when it starts, saying so while it waits
    /// ([`WAITING_FOR_CLIENT`]), and a close meanwhile ends the questions
    /// and starts nothing (#413).
    pub client: Option<ClientAlgorithms>,
}

/// What a system ssh tab says it waits for while the client is asked what
/// it knows ([`super::SessionEvent::Waiting`], #413).
pub const WAITING_FOR_CLIENT: &str = "asking ssh which algorithms it supports";

/// What the tab says, once, when something is typed while the client is
/// asked: nothing typed then reaches the client (#413).
pub const TYPED_WHILE_ASKING: &str = "what is typed before ssh starts is not sent";

/// The system's ssh client for `host`, with the outdated algorithms
/// allowed and the host key checked against the app's (see the module's
/// documentation). `program` is [`SYSTEM_SSH_PROGRAM`] unless the user
/// points at another client. `client` is what [`ask_client_algorithms`]
/// found.
pub fn system_ssh_target(
    program: Option<&str>,
    host: &SystemSshHost,
    environment: Vec<(String, String)>,
    client: &ClientAlgorithms,
) -> SystemSshTarget {
    SystemSshTarget {
        client: Some(client.clone()),
        ..system_ssh_target_asking(program, host, environment)
    }
}

/// [`system_ssh_target`] whose session asks the client what it knows when
/// it starts (#413): the tab exists at once and says what it waits for,
/// rather than nothing showing while a slow client is asked.
pub fn system_ssh_target_asking(
    program: Option<&str>,
    host: &SystemSshHost,
    environment: Vec<(String, String)>,
) -> SystemSshTarget {
    SystemSshTarget {
        program: program.unwrap_or(SYSTEM_SSH_PROGRAM).into(),
        host: SystemSshHost {
            host: host.host.trim().to_owned(),
            // The client runs in the private folder: a relative key file
            // is taken against the app's own working directory, as an SSH
            // session reads it.
            identity_file: host
                .identity_file
                .as_ref()
                .map(|file| std::path::absolute(file).unwrap_or_else(|_| file.clone())),
            ..host.clone()
        },
        environment,
        client: None,
    }
}

/// The alias given for a host whose name the known-hosts file or the
/// client's option parsing could misread.
pub const FALLBACK_HOST_KEY_ALIAS: &str = "enodix-device";

/// The name the client looks the device up by in the known-hosts files
/// (`HostKeyAlias`), whatever its port: the host's name or address,
/// trimmed, in lower case. Letters of any script (an IDN), digits, `.`,
/// `-`, `_` and `:` are kept; a name with anything else (an IPv6 zone's
/// `%`, a comma, a wildcard, a quote, `$`) or starting with `-`, `#`, `@`
/// or `|` gets [`FALLBACK_HOST_KEY_ALIAS`]. The alias only names the
/// entries of a file written for this one host, so any name serves.
pub fn host_key_alias(host: &str) -> String {
    let host = host.trim().to_ascii_lowercase();
    let plain = !host.is_empty()
        && !host.starts_with(['-', '#', '@', '|'])
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'));
    if plain {
        host
    } else {
        FALLBACK_HOST_KEY_ALIAS.into()
    }
}

/// The session's known-hosts file in the private folder.
pub const KNOWN_HOSTS_FILE: &str = "known_hosts";

/// The file in the private folder holding the public half of the agent
/// key the host's profile names ([`SystemSshHost::agent_key`], #262).
pub const AGENT_KEY_FILE: &str = "agent_key.pub";

/// The file in the private folder the client writes the fetched key into.
pub const SCANNED_FILE: &str = "scanned_host_key";

/// The identity the fetching client is pointed at: never created.
pub const NO_IDENTITY_FILE: &str = "no_identity";

/// The file in a private folder that its session holds locked while it
/// runs, so that the sweep of folders left by a crash passes it by.
pub const PRIVATE_FOLDER_LOCK: &str = "in_use";

/// The prefix of the private folder's name, in
/// [`private_folders_root`].
pub const PRIVATE_FOLDER_PREFIX: &str = "enodix-ssh-";

/// Where the sessions' private folders are made: a folder of this user's
/// alone, never one other users write in (#356). On Linux (and the other
/// Unix systems but macOS) the user's runtime folder (`XDG_RUNTIME_DIR`)
/// when it is what the XDG specification says it is (a folder this user
/// owns that no one else can open: after `su` or `sudo` without a login it
/// can still name the other user's, and some setups point it at `/tmp`),
/// else the user's cache folder (`XDG_CACHE_HOME`, else `~/.cache`), and
/// the shared temporary folder only when the user has neither (no `HOME`).
/// On Windows and macOS the temporary folder, which is the user's own
/// there.
pub fn private_folders_root() -> PathBuf {
    let variable = |name: &str| std::env::var_os(name).map(PathBuf::from);
    private_folders_root_from(
        variable("XDG_RUNTIME_DIR").as_deref(),
        variable("XDG_CACHE_HOME").as_deref(),
        variable("HOME").as_deref(),
    )
}

/// [`private_folders_root`] with these values of `XDG_RUNTIME_DIR`,
/// `XDG_CACHE_HOME` and `HOME` (relative ones are not taken). The three
/// are not looked at on Windows and macOS.
pub fn private_folders_root_from(
    runtime: Option<&Path>,
    cache: Option<&Path>,
    home: Option<&Path>,
) -> PathBuf {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        fn absolute(path: Option<&Path>) -> Option<&Path> {
            path.filter(|path| path.is_absolute())
        }
        if let Some(runtime) = absolute(runtime).filter(|path| users_own_folder(path)) {
            return runtime.to_path_buf();
        }
        if let Some(cache) = absolute(cache)
            .map(Path::to_path_buf)
            .or_else(|| absolute(home).map(|home| home.join(".cache")))
        {
            return cache;
        }
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    let _ = (runtime, cache, home);
    std::env::temp_dir()
}

/// Whether `path` is a folder this user owns that no one else can open.
#[cfg(all(unix, not(target_os = "macos")))]
fn users_own_folder(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|metadata| {
        metadata.is_dir()
            && owned_by_this_user(&metadata)
            && metadata.permissions().mode() & 0o077 == 0
    })
}

/// The ssh client `program` as the path to start: a name with no folder in
/// it (`ssh`) is looked for in the folders of the `PATH`, the absolute ones
/// only, so that a file of that name in the current folder is never taken
/// for it (an empty or relative `PATH` entry would name the current
/// folder); on Windows with the extensions of `PATHEXT` too. A path is
/// taken as it is: one the user gave relative to a folder (`bin/ssh`) is
/// taken against the app's current folder, as the user wrote it. `None`
/// when the name is in no folder of the `PATH`.
pub fn find_program(program: &str) -> Option<PathBuf> {
    find_program_in(program, std::env::var_os("PATH").as_deref())
}

/// [`find_program`] with `path` for the `PATH`.
pub fn find_program_in(program: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let given = Path::new(program);
    if given.components().count() != 1 || given.is_absolute() {
        return Some(given.to_path_buf());
    }
    let names: Vec<String> = if cfg!(windows) && given.extension().is_none() {
        let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        extensions
            .split(';')
            .filter(|extension| !extension.is_empty())
            .map(|extension| format!("{program}{}", extension.to_ascii_lowercase()))
            .collect()
    } else {
        vec![program.to_owned()]
    };
    std::env::split_paths(path?)
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .find(|candidate| is_program(candidate))
}

/// Whether `path` is a file that can be run (on Unix, with an execute bit).
pub(super) fn is_program(path: &Path) -> bool {
    let metadata = fs::metadata(path);
    // An app of the Microsoft Store is a link in `WindowsApps` that Windows
    // starts but does not follow for anything else.
    #[cfg(windows)]
    let metadata = metadata.or_else(|_| fs::symlink_metadata(path));
    let Ok(metadata) = metadata else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

/// How long the client may take to connect and finish the key exchange
/// (`ConnectTimeout`, which OpenSSH applies to both) when it fetches the
/// key; how long the fetch may take in all; and how often its file is
/// looked at meanwhile.
const SCAN_CONNECT_TIMEOUT: u64 = 10;
const SCAN_LIMIT: Duration = Duration::from_secs(SCAN_CONNECT_TIMEOUT + 5);
const SCAN_POLL: Duration = Duration::from_millis(50);

/// How old a private folder no session holds must be before a sweep
/// removes it (one made a moment ago may not be locked yet).
const STALE_AFTER: Duration = Duration::from_secs(10 * 60);

impl SystemSshTarget {
    /// The proxy its first jump host is reached through, if any.
    pub(super) fn proxy_mut(&mut self) -> Option<&mut super::Proxy> {
        self.host
            .jumps
            .as_mut()
            .and_then(|jumps| jumps.proxy.as_mut())
    }

    /// The command for the session, to start in `folder` (the session's
    /// private folder, holding [`KNOWN_HOSTS_FILE`]): the client with the
    /// outdated algorithms allowed, checking the host key strictly against
    /// that file (its only source of trust) and reading no configuration
    /// file. The file is named without a path, as the client reads it from
    /// where it starts: no folder name (a user's `O'Brien`, a `$`, a space)
    /// ever goes through the client's own splitting of option values, which
    /// takes quotes and `${...}` apart. A host with an
    /// [`SystemSshHost::agent_key`] is given [`AGENT_KEY_FILE`], which the
    /// folder must hold.
    pub fn command(&self, folder: &Path) -> LocalTarget {
        self.session_command(folder, None)
    }

    /// [`Self::command`] for a client that goes through the app's tunnel to
    /// a host behind jump hosts: it connects to `local_port` on the
    /// loopback address, and checks the key there as the device's
    /// (`HostKeyAlias` stays the device's name).
    pub fn tunnelled_command(&self, folder: &Path, local_port: u16) -> LocalTarget {
        self.session_command(folder, Some(local_port))
    }

    fn session_command(&self, folder: &Path, tunnel: Option<u16>) -> LocalTarget {
        let mut args = self.start();
        for (option, value) in [
            ("StrictHostKeyChecking", "yes"),
            ("UserKnownHostsFile", KNOWN_HOSTS_FILE),
            ("GlobalKnownHostsFile", KNOWN_HOSTS_FILE),
            ("CheckHostIP", "no"),
            ("UpdateHostKeys", "no"),
        ] {
            push_option(&mut args, option, value);
        }
        if let Some(identity) = self
            .host
            .identity_file
            .as_deref()
            .and_then(identity_argument)
        {
            args.push("-i".into());
            args.push(identity);
            push_option(&mut args, "IdentitiesOnly", "yes");
        } else if let Some(choice) = &self.host.agent_key {
            // The public half only: the client finds the key in the agent
            // and asks the agent to sign (#262). Named without a path, as
            // the client starts in the folder.
            args.push("-i".into());
            args.push(AGENT_KEY_FILE.into());
            if choice.only {
                push_option(&mut args, "IdentitiesOnly", "yes");
            }
        }
        self.finish(args, folder, tunnel)
    }

    /// The command that only fetches the device's host key, to start in
    /// `folder`: it writes the key it is shown into [`SCANNED_FILE`] there
    /// (which must exist; it may hold `@cert-authority` lines, so that a
    /// host certificate they vouch for is taken without writing anything)
    /// and tries no login. No password or question is asked, no agent or
    /// identity is used ([`NO_IDENTITY_FILE`] is never created), nothing is
    /// opened on the device, and connecting and the key exchange are given
    /// [`SCAN_CONNECT_TIMEOUT`] seconds.
    pub fn scan_command(&self, folder: &Path) -> LocalTarget {
        self.fetch_command(folder, None)
    }

    /// [`Self::scan_command`] through the app's tunnel at `local_port`, as
    /// [`Self::tunnelled_command`].
    pub fn tunnelled_scan_command(&self, folder: &Path, local_port: u16) -> LocalTarget {
        self.fetch_command(folder, Some(local_port))
    }

    fn fetch_command(&self, folder: &Path, tunnel: Option<u16>) -> LocalTarget {
        let mut args = self.start();
        // `IdentityAgent` is newer than some clients (7.3): an older one
        // skips it rather than refusing the whole command.
        push_option(&mut args, "IgnoreUnknown", "IdentityAgent");
        let timeout = SCAN_CONNECT_TIMEOUT.to_string();
        for (option, value) in [
            ("StrictHostKeyChecking", "no"),
            ("UserKnownHostsFile", SCANNED_FILE),
            ("GlobalKnownHostsFile", SCANNED_FILE),
            ("CheckHostIP", "no"),
            ("UpdateHostKeys", "no"),
            ("HashKnownHosts", "no"),
            ("BatchMode", "yes"),
            ("PasswordAuthentication", "no"),
            ("KbdInteractiveAuthentication", "no"),
            ("PubkeyAuthentication", "no"),
            ("IdentitiesOnly", "yes"),
            ("IdentityFile", NO_IDENTITY_FILE),
            ("IdentityAgent", "none"),
            ("ConnectTimeout", timeout.as_str()),
            ("LogLevel", "ERROR"),
        ] {
            push_option(&mut args, option, value);
        }
        // No terminal, no shell, no command.
        args.push("-T".into());
        args.push("-N".into());
        self.finish(args, folder, tunnel)
    }

    /// The arguments both commands start with.
    fn start(&self) -> Vec<String> {
        let mut args = vec!["-F".to_owned(), "none".to_owned()];
        for (option, value) in self.client.as_ref().map(legacy_options).unwrap_or_default() {
            push_option(&mut args, option, &value);
        }
        push_option(&mut args, "HostKeyAlias", &host_key_alias(&self.host.host));
        args
    }

    /// The port, user and host after `args`, as the command to run in
    /// `folder`: the device's, or the loopback address and `tunnel`'s port.
    fn finish(&self, mut args: Vec<String>, folder: &Path, tunnel: Option<u16>) -> LocalTarget {
        let (host, port) = match tunnel {
            Some(port) => (Ipv4Addr::LOCALHOST.to_string(), port),
            None => (self.host.host.clone(), self.host.port),
        };
        args.push("-p".into());
        args.push(port.to_string());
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
        args.push(host);
        LocalTarget {
            program: self.program.clone(),
            args,
            folder: Some(folder.to_path_buf()),
            environment: self.environment.clone(),
        }
    }
}

fn push_option(args: &mut Vec<String>, option: &str, value: &str) {
    args.push("-o".into());
    args.push(format!("{option}={value}"));
}

/// The key file as the argument of `-i`, which the client does not split
/// but expands: `%` is doubled (`%%` is a `%`). A path with `${`, which the
/// client would take for a variable and cannot be told not to, is not
/// passed, and the session ends before the client starts (`prepare`): the
/// client would otherwise offer its default identities.
fn identity_argument(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    (!text.contains("${")).then(|| text.replace('%', "%%"))
}

/// The session's private folder: made new, readable by the user alone
/// (`0700` on Unix; on Windows the user's own temporary folder, which
/// others cannot open), held locked while the session runs, and removed
/// with everything in it when dropped.
struct PrivateFolder {
    path: PathBuf,
    /// The locked [`PRIVATE_FOLDER_LOCK`]; let go of before the folder is removed.
    lock: Option<fs::File>,
}

impl PrivateFolder {
    /// Sweeps what crashes left, then makes the folder: on a blocking
    /// thread, never an async worker (the sweep opens files and removes
    /// folders).
    async fn make() -> io::Result<Self> {
        tokio::task::spawn_blocking(Self::create)
            .await
            .unwrap_or_else(|error| Err(io::Error::other(error)))
    }

    fn create() -> io::Result<Self> {
        let root = private_folders_root();
        crate::private::make_folders(&root)?;
        sweep_stale(&root, STALE_AFTER);
        let path = root.join(format!("{PRIVATE_FOLDER_PREFIX}{}", uuid::Uuid::new_v4()));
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
        let mut folder = Self { path, lock: None };
        let lock = folder.create_file(PRIVATE_FOLDER_LOCK)?;
        lock.lock()?;
        folder.lock = Some(lock);
        Ok(folder)
    }

    fn path(&self) -> &Path {
        &self.path
    }

    /// Makes a new file `name` in the folder (`0600` on Unix).
    fn create_file(&self, name: &str) -> io::Result<fs::File> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(self.path.join(name))
    }

    /// Writes a new file `name` in the folder.
    fn write(&self, name: &str, text: &str) -> io::Result<PathBuf> {
        use std::io::Write;
        self.create_file(name)?.write_all(text.as_bytes())?;
        Ok(self.path.join(name))
    }
}

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        drop(self.lock.take());
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Removes the private folders in `temporary` that a session left behind
/// (the app ended before the session did): those older than `stale_after`
/// whose lock file no session holds. A folder in use is never removed: its
/// session holds the lock (and on Windows its client runs in it).
///
/// Only this user's own folders are looked at (on Unix), and in them only
/// a regular lock file is opened: it is opened without following a link
/// and without waiting (a FIFO put there would otherwise block the sweep
/// for ever, #356), and anything else there leaves the folder as it is.
/// It blocks on the file system: run it off the async workers.
pub fn sweep_stale(temporary: &Path, stale_after: Duration) {
    let Ok(entries) = fs::read_dir(temporary) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(PRIVATE_FOLDER_PREFIX)
        {
            continue;
        }
        let path = entry.path();
        // Not a link to elsewhere: only a folder of its own.
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        let old = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= stale_after);
        if !metadata.is_dir() || !old || !owned_by_this_user(&metadata) {
            continue;
        }
        let free = match open_lock(&path.join(PRIVATE_FOLDER_LOCK)) {
            Ok(file) => {
                file.metadata().is_ok_and(|metadata| metadata.is_file()) && file.try_lock().is_ok()
            }
            // Left before its lock file was made.
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        };
        if free {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// Whether the file whose `metadata` this is belongs to the user running
/// the app (always on Windows, where the folder is the user's own).
fn owned_by_this_user(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        metadata.uid() == unsafe { libc::geteuid() }
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

/// Opens a private folder's lock file for the sweep: on Unix never through
/// a link, and without waiting for a writer should it be a FIFO.
fn open_lock(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    options.open(path)
}

/// Runs one session of the system's ssh client over `link` until it ends:
/// the jump hosts connected and the host key settled with the app's known
/// hosts first, then the client in a pseudo terminal.
pub(super) async fn run(
    mut target: SystemSshTarget,
    known_hosts: KnownHosts,
    link: &mut Link,
) -> CloseReason {
    let allowed = match crate::policy::in_force().outdated_client() {
        Ok(allowed) => allowed,
        Err(forbidden) => return CloseReason::Failed(OpenError::Forbidden(forbidden)),
    };
    if target.client.is_none() {
        target.client = kept_client_algorithms(Some(&target.program));
    }
    if target.client.is_none() {
        // Asked here, in the tab that exists already, rather than before
        // it (#413): a client slow to start the first time can take up to
        // `QUERY_LIMIT`. Said only when the client is really asked (a kept
        // answer is not), and no longer once it has answered. Closing the
        // tab drops the questions, which ends the clients still running
        // (`kill_on_drop`; a `.cmd` wrapper's own children are not).
        link.report(super::SessionEvent::Waiting(Some(
            WAITING_FOR_CLIENT.into(),
        )));
        let (prompter, _asker, replies) = link.askers();
        let asked = tokio::select! {
            asked = ask_client_algorithms(Some(&target.program)) => asked,
            () = link.close_requested_noting_input(
                &replies,
                Some((&prompter, TYPED_WHILE_ASKING)),
            ) => return CloseReason::ClosedLocally,
        };
        link.report(super::SessionEvent::Waiting(None));
        target.client = Some(asked);
    }
    let prepared = match prepare(&target, &known_hosts, link, allowed).await {
        Ok(prepared) => prepared,
        Err(reason) => return reason,
    };
    // The client does not see its way end: it would wait on its terminal.
    link.carried_by = prepared
        .route
        .as_ref()
        .map(|route| Box::pin(until_lost(std::sync::Arc::downgrade(&route.chain))) as super::Gone);
    let mut reason = local::run(prepared.command.clone(), link).await;
    let lost = link.carried_by.is_none();
    if let Some(route) = &prepared.route {
        if lost || matches!(reason, CloseReason::LocalExited { .. }) {
            reason = route.chain.why_ended().await.unwrap_or(reason);
        }
    }
    // The client has ended (`local::run` waits for it): the file goes, and
    // so do the tunnel and the jump hosts' connections.
    drop(prepared);
    reason
}

/// How often the jump hosts' connections of a session are looked at.
const ROUTE_POLL: Duration = Duration::from_millis(200);

/// Resolves once a jump host's connection of `chain` has ended.
async fn until_lost(chain: std::sync::Weak<JumpConnections>) {
    while chain.upgrade().is_some_and(|chain| chain.lost().is_none()) {
        tokio::time::sleep(ROUTE_POLL).await;
    }
}

/// What the session's client is started with, and what must last while
/// it runs.
struct Prepared {
    command: LocalTarget,
    /// The port the client connects to, for a host behind jump hosts.
    _tunnel: Option<OneConnection>,
    /// The jump hosts' connections the tunnel goes through.
    route: Option<Route>,
    /// Holds the session's known-hosts file.
    _folder: PrivateFolder,
}

/// The way to a device behind jump hosts: the app's connections to them,
/// and where the last one is to connect.
struct Route {
    chain: std::sync::Arc<JumpConnections>,
    host: String,
    port: u16,
    timeout: Duration,
}

impl Route {
    /// Connects the jump hosts of `target` (which has some), asking the
    /// user over `link` what an SSH session through them would ask: each
    /// hop's host key is checked against the app's known hosts, and each
    /// logs in with its own credential profile.
    async fn connect(
        target: &SystemSshTarget,
        jumps: &SystemSshJumps,
        known_hosts: &KnownHosts,
        link: &mut Link,
    ) -> Result<Self, CloseReason> {
        let (prompter, asker, replies) = link.askers();
        let asker = std::sync::Arc::new(tokio::sync::Mutex::new(asker));
        let connected = tokio::select! {
            connected = open_jump_chain(
                &jumps.jump_hosts,
                jumps.proxy.as_ref(),
                known_hosts,
                &asker,
                prompter,
            ) => connected,
            () = link.close_requested(&replies) => return Err(CloseReason::ClosedLocally),
        };
        let chain = connected.map_err(super::ssh::failed_to_open)?;
        let (shared, used_again) = chain.shared();
        link.goes_through(shared, used_again);
        Ok(Self {
            chain: Arc::new(chain),
            host: target.host.host.clone(),
            port: target.host.port,
            timeout: jumps.connect_timeout,
        })
    }

    /// A new loopback port that carries one connection to the device: the
    /// last jump host reaches the device first, so that a device it cannot
    /// reach ends the tab with the reason rather than the client's.
    async fn open_one(&self, link: &mut Link) -> Result<OneConnection, CloseReason> {
        let (_prompter, _asker, replies) = link.askers();
        let forwarded = tokio::select! {
            forwarded = self.chain.forward(&self.host, self.port, self.timeout) => forwarded,
            () = link.close_requested(&replies) => return Err(CloseReason::ClosedLocally),
        };
        let channel = forwarded.map_err(CloseReason::Failed)?;
        OneConnection::listen(channel).await.map_err(|error| {
            CloseReason::Failed(OpenError::Connect(format!(
                "cannot listen on the loopback address for the system's ssh client: {error}"
            )))
        })
    }
}

/// A port on the loopback address (`127.0.0.1` only, a new one each time)
/// that takes the first connection made to it and carries that connection
/// over `channel`. The port stays held, accepting nothing more, until the
/// connection ends: let go of at once, another local user could bind it
/// and stand in for the device to the client's next run. On Windows it is
/// bound with `SO_EXCLUSIVEADDRUSE`, so no `SO_REUSEADDR` socket can take
/// it either. Dropping it stops all of it.
struct OneConnection {
    port: u16,
    /// Dropped with it, which ends its task: the channel to the device is
    /// closed first, as others may use the jump host's connection (#125).
    _carrying: tokio::sync::oneshot::Sender<()>,
}

impl OneConnection {
    async fn listen(channel: russh::Channel<russh::client::Msg>) -> io::Result<Self> {
        let listener = TcpListener::from_std(loopback_listener()?)?;
        let port = listener.local_addr()?.port();
        let (carrying, mut dropped) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted.ok(),
                _ = &mut dropped => None,
            };
            let Some((socket, _)) = accepted else {
                let _ = channel.close().await;
                return;
            };
            // One connection: nothing more is accepted, but the port is
            // held until it ends (anything else connecting waits in the
            // backlog and is reset then).
            let unread = Unread::new(UnreadLimits::default(), Arc::default());
            let _ = crate::tunnel::pump_until(socket, channel, unread, dropped).await;
            drop(listener);
        });
        Ok(Self {
            port,
            _carrying: carrying,
        })
    }
}

/// A listening socket on `127.0.0.1` at a port the system picks, with no
/// address reuse, exclusive on Windows.
fn loopback_listener() -> io::Result<std::net::TcpListener> {
    use socket2::{Domain, Socket, Type};

    let socket = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    #[cfg(windows)]
    exclusive_address_use(&socket)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())?;
    socket.listen(1)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// `SO_EXCLUSIVEADDRUSE`: no other socket may bind the same address, not
/// even one that asks for `SO_REUSEADDR`.
#[cfg(windows)]
pub(crate) fn exclusive_address_use(socket: &socket2::Socket) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, SOCKET, SOCKET_ERROR, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
    };

    let on: i32 = 1;
    // SAFETY: a valid socket, and a pointer to an `i32` of the size given.
    let result = unsafe {
        setsockopt(
            socket.as_raw_socket() as SOCKET,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&on as *const i32).cast(),
            std::mem::size_of::<i32>() as i32,
        )
    };
    if result == SOCKET_ERROR {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The private folder holding the session's known-hosts file, the command
/// that uses it and, for a host behind jump hosts, the way there; or why
/// the session ends before the client starts.
async fn prepare(
    target: &SystemSshTarget,
    known_hosts: &KnownHosts,
    link: &mut Link,
    _allowed: crate::policy::OutdatedClient,
) -> Result<Prepared, CloseReason> {
    let failed = |reason: String| CloseReason::Failed(OpenError::KnownHosts(reason));
    // The client by its full path, found on the `PATH` (never in the
    // current folder, #356).
    let Some(program) = find_program(&target.program) else {
        return Err(CloseReason::Failed(OpenError::Connect(format!(
            "the system's ssh client \"{}\" is in no folder of the PATH: install the OpenSSH client",
            target.program
        ))));
    };
    // The command holds the program as text: a path that is not UTF-8 is
    // refused rather than mangled into another.
    let Ok(program) = program.into_os_string().into_string() else {
        return Err(CloseReason::Failed(OpenError::Connect(format!(
            "the system's ssh client \"{}\" was found in a folder whose name is not valid UTF-8, which the app cannot start a program from: put the client in another folder of the PATH",
            target.program
        ))));
    };
    let target = &SystemSshTarget {
        program,
        ..target.clone()
    };
    // A list the client did not give leaves its outdated algorithms out:
    // said in plain words, so that the client's own refusal that may
    // follow is not all the user sees (#408).
    if let Some(why) = target
        .client
        .as_ref()
        .and_then(|client| client.unasked.as_ref())
    {
        let (prompter, _asker, _replies) = link.askers();
        prompter.notice(&format!(
            "could not ask ssh which algorithms it supports: {why}. It starts without the outdated algorithms it could not confirm, so a device that needs them may refuse it"
        ));
    }
    let host = &target.host;
    if let Some(file) = &host.identity_file {
        if identity_argument(file).is_none() {
            // Left out, the client would offer its default keys and the
            // agent's instead of the profile's: not what the user chose.
            return Err(CloseReason::Failed(OpenError::Connect(format!(
                "the credential profile's key file {} has \"${{\" in its path, which the system's ssh client reads as a variable: move or rename the key file",
                file.display()
            ))));
        }
    }
    // The agent key the profile names (#262), before anything connects:
    // "only this key" with a key the agent does not hold ends the session
    // here, as an SSH session's login fails, rather than letting the
    // client offer every other key.
    let agent_key = match &host.agent_key {
        Some(choice) if host.identity_file.is_none() => {
            let agent = super::agent::openssh_client_agent(&target.environment);
            match super::agent::chosen_public_key(&agent, choice).await {
                Ok(Some(key)) => Some(key),
                Err(error) if choice.only => {
                    return Err(CloseReason::Failed(OpenError::Agent(error)));
                }
                Ok(None) => {
                    let (prompter, _asker, _replies) = link.askers();
                    prompter.notice(&format!(
                        "the SSH agent holds no key named {}: ssh offers the agent's keys and its own in its usual order",
                        choice.key
                    ));
                    None
                }
                Err(error) => {
                    let (prompter, _asker, _replies) = link.askers();
                    prompter.notice(&format!("{error}: ssh offers the keys it finds itself"));
                    None
                }
            }
        }
        _ => None,
    };
    let unnamed;
    let target = if host.agent_key.is_some() && agent_key.is_none() {
        // No key file to name: the client is not pointed at one.
        unnamed = SystemSshTarget {
            host: SystemSshHost {
                agent_key: None,
                ..host.clone()
            },
            ..target.clone()
        };
        &unnamed
    } else {
        target
    };
    let host = &target.host;
    let alias = host_key_alias(&host.host);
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
    if trusted.is_empty()
        && !known_hosts
            .revoked_remembered(&host.host, host.port)
            .map_err(read)?
            .is_empty()
    {
        // The one key remembered is revoked: not a host to trust anew.
        return Err(revoked_message());
    }
    // The jump hosts, before anything is fetched through them.
    let route = match &host.jumps {
        Some(jumps) if !jumps.jump_hosts.is_empty() => {
            Some(Route::connect(target, jumps, known_hosts, link).await?)
        }
        _ => None,
    };
    let folder = PrivateFolder::make().await.map_err(|error| {
        failed(format!(
            "cannot make a private folder for the host keys of the system's ssh client: {error}"
        ))
    })?;
    if let Some(key) = &agent_key {
        let text = key
            .to_openssh()
            .map_err(|error| failed(format!("cannot write the agent key: {error}")))?;
        folder
            .write(AGENT_KEY_FILE, &format!("{text}\n"))
            .map_err(|error| {
                failed(format!(
                    "cannot write the agent key for the system's ssh client: {error}"
                ))
            })?;
    }
    let lines = |marker: &str, keys: &[PublicKey]| -> Result<String, CloseReason> {
        let mut text = String::new();
        for key in keys {
            let key = key
                .to_openssh()
                .map_err(|error| failed(format!("cannot write a host key: {error}")))?;
            text.push_str(&format!("{marker}{alias} {key}\n"));
        }
        Ok(text)
    };
    let vouching = lines("@cert-authority ", &authorities)?;

    // No plain key trusted: the device's key is fetched and asked about. A
    // host certificate the authorities vouch for writes nothing (the
    // fetch is given them), so such a host is not asked about; a plain
    // key, or a certificate they do not vouch for, is.
    if trusted.is_empty() {
        // Its own connection through the jump hosts, gone with the fetch.
        let tunnel = match &route {
            Some(route) => Some(route.open_one(link).await?),
            None => None,
        };
        let (_prompter, mut asker, replies) = link.askers();
        let scanned = tokio::select! {
            scanned = scan(target, &folder, &vouching, tunnel.as_ref().map(|one| one.port)) => scanned,
            () = link.close_requested(&replies) => return Err(CloseReason::ClosedLocally),
        };
        drop(tunnel);
        match scanned {
            Scanned::TimedOut => {
                return Err(CloseReason::Failed(OpenError::Connect(format!(
                    "the system's ssh client could not get the device's host key within {} s: the device did not answer, or did not finish the key exchange",
                    SCAN_LIMIT.as_secs()
                ))));
            }
            // Nothing fetched: the file stays without a key for the host,
            // and the client refuses it with its own words (it could not
            // connect, or could not agree on algorithms), or takes the
            // certificate the authorities vouch for.
            Scanned::Nothing => {}
            Scanned::Key(key) => {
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
                    // The fetch writes a certificate's key only when the
                    // authorities do not vouch for it; which of the two the
                    // device presented is not known here.
                    certificate: None,
                    moved: None,
                    unvouched: !authorities.is_empty(),
                    cannot_remember: crate::known_hosts::not_rememberable(&host.host)
                        .map(Into::into),
                    ca_file: None,
                    tls: None,
                    proxy_command: None,
                    anti_idle: None,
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
    }

    let text = lines("", &trusted)? + &vouching + &lines("@revoked ", &revoked)?;
    folder.write(KNOWN_HOSTS_FILE, &text).map_err(|error| {
        failed(format!(
            "cannot write the host keys for the system's ssh client: {error}"
        ))
    })?;
    let tunnel = match &route {
        Some(route) => Some(route.open_one(link).await?),
        None => None,
    };
    let command = match &tunnel {
        Some(one) => target.tunnelled_command(folder.path(), one.port),
        None => target.command(folder.path()),
    };
    Ok(Prepared {
        command,
        _tunnel: tunnel,
        route,
        _folder: folder,
    })
}

/// What fetching the key found.
enum Scanned {
    Key(PublicKey),
    /// The client ended without writing a key: it could not connect or
    /// agree on algorithms, or a vouched-for certificate needed none.
    Nothing,
    /// The client neither wrote a key nor ended within [`SCAN_LIMIT`].
    TimedOut,
}

/// Runs the client to fetch the device's host key
/// ([`SystemSshTarget::scan_command`]), its file starting with `vouching`.
/// The client is stopped as soon as the key is in the file, after
/// [`SCAN_LIMIT`], and when this is dropped.
async fn scan(
    target: &SystemSshTarget,
    folder: &PrivateFolder,
    vouching: &str,
    tunnel: Option<u16>,
) -> Scanned {
    let Ok(scanned) = folder.write(SCANNED_FILE, vouching) else {
        return Scanned::Nothing;
    };
    let command = match tunnel {
        Some(port) => target.tunnelled_scan_command(folder.path(), port),
        None => target.scan_command(folder.path()),
    };
    let mut process = std::process::Command::new(&command.program);
    process
        .args(&command.args)
        .current_dir(folder.path())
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
    let Ok(child) = process.spawn() else {
        return Scanned::Nothing;
    };
    let mut child = Stopped(child);
    let deadline = Instant::now() + SCAN_LIMIT;
    loop {
        if let Some(key) = scanned_key(&scanned) {
            return Scanned::Key(key);
        }
        match child.0.try_wait() {
            Ok(None) if Instant::now() < deadline => {}
            Ok(None) => return Scanned::TimedOut,
            Ok(Some(_)) => return scanned_key(&scanned).map_or(Scanned::Nothing, Scanned::Key),
            Err(_) => return Scanned::Nothing,
        }
        tokio::time::sleep(SCAN_POLL).await;
    }
}

/// The first whole plain entry in the client's known-hosts file `file`: a
/// host name, then the key.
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
