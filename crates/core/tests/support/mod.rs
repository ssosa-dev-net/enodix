//! Session test harness: an SSH server that runs inside the test process.
//!
//! The spec's session tests use a containerised OpenSSH server; this harness
//! is the fallback for machines without Docker. It speaks the real SSH
//! protocol (key exchange, authentication, channels, pty and window-change
//! requests) through `russh`'s server side, with a small scripted shell
//! behind it instead of a real one.
//!
//! The scripted shell echoes input like a tty (Enter is CR, LF or CR LF)
//! and understands:
//!
//! | line         | effect                                            |
//! |--------------|---------------------------------------------------|
//! | `size`       | prints the pty size as `<cols>x<rows>`            |
//! | `term`       | prints the terminal type the pty request named    |
//! | `colors`     | prints [`COLOR_OUTPUT`]                           |
//! | `fullscreen` | prints [`FULLSCREEN_OUTPUT`]                      |
//! | `lines <n>`  | prints `line 1` to `line <n>`, one per row          |
//! | `flood`      | prints [`FLOOD_LINE`] without end until Ctrl+C    |
//! | `later <s> <text>` | prompts at once, prints `<text>` `<s>` seconds later |
//! | `later-lines <s> <n>` | prompts at once, prints `line 1` to `line <n>` `<s>` seconds later |
//! | `exit [n]`   | ends the shell with exit status `n` (default 0)   |
//! | `drop`       | drops the connection without ending the shell     |
//! | `freeze`     | the connection stops answering anything (silent)  |
//! | `raw <hex>...` | sends each argument's bytes (hex) as a data message of its own, then the prompt |
//! | `slowly <ms> <text>` | sends `<text>` a byte at a time, `<ms>` apart, then the prompt |
//! | `burst <n>`  | prints `line 1` to `line <n>` and ends the shell (exit status 0) in the same breath |
//! | `burst <n> bye` | the same, and then the whole connection        |
//! | `sx`, `rx`, `sb`, `rb`, `sz`, `rz` ... | a file transfer program ([`transfer_programs`]), then the prompt |
//! | `cooked <program>` | the same behind a PTY that changes CR and LF     |
//!
//! [`TestSshServer::quirks`] makes a server misbehave on purpose (#118):
//! close or go silent at a stage of the login ([`ServerQuirks::misbehave_at`]),
//! send a login banner or output before confirming the shell, read input
//! slowly. [`TestSshServer::start_tuned`] changes its russh configuration
//! (rekeying limits, say).
//!
//! A server started with [`TestSshServer::start_device`] runs the shell in
//! device mode, like a network device's CLI: its prompt is `<hostname># `
//! ([`device_prompt`]) instead of [`PROMPT`], and besides the lines above it
//! understands `show hostname` (prints the hostname) and `echo <text>`
//! (prints the text); any other line prints [`UNKNOWN_COMMAND`] and the line.
//! Device mode also behaves like a device a job has to cope with:
//!
//! | line                  | effect                                          |
//! |-----------------------|-------------------------------------------------|
//! | `lines <n>`           | paged: [`PAGE_LENGTH`] lines, then [`MORE`]; any key but `q` shows the next page |
//! | `retype <ms> ...`     | redraws the prompt and the line as typed, no line break, then quiet for `<ms>`, then the line break and the prompt |
//! | `splitmore <n> <ms>`  | like `lines <n>`, the pager line in two reads `<ms>` apart |
//! | `terminal length <n>` | pages of `n` lines; `0` turns paging off        |
//! | `ask <text>`          | shows `<text> `[`CONFIRM`] and takes a line (echoed); prints [`CONFIRMED`] and the line, then the prompt |
//! | `enable`              | asks [`ENABLE_QUESTION`] (input not echoed); [`ENABLE_SECRET`] gives the `#` prompt, a wrong one asks again, three wrong print [`BAD_SECRETS`] |
//! | `disable`             | back to the unprivileged prompt                 |
//! | `hang`                | never answers (Ctrl+C gives the prompt back)    |
//! | `pause <ms>`          | prints the prompt after `<ms>` milliseconds     |
//! | `drip <n> <ms>`       | prints `line 1` to `line <n>`, one every `<ms>` milliseconds, then the prompt |
//! | `halt <ms> <text>`    | prints `<text>`, nothing for `<ms>`, then the line break, [`HALT_REST`] and the prompt |
//! | `log <ms> <text>`     | the prompt, then after `<ms>` the text on a line of its own and the prompt again |
//! | `prompt <name>` / `rename <name>` | the prompt shows `<name>` from now on (no name: the hostname) |
//! | `prompt-as <text>`    | the prompt is `<text>` and a blank from now on, as written (no text: the device's own again) |
//! | `show running-config` | prints [`device_config`]: two `! ` header lines (the second a [`CONFIG_TIME`] line that changes every time), `hostname <hostname>`, the lines `configure` added, `end`; unprivileged, [`INVALID_INPUT`] (as IOS) |
//! | `configure <line>`    | adds `<line>` to the configuration (shared by every connection to the server; also [`TestSshServer::configure`]) |
//!
//! [`TestSshServer::start_device`] starts privileged (`<hostname># `);
//! [`TestSshServer::start_unprivileged_device`] starts at `<hostname>> `
//! ([`unprivileged_prompt`]) and needs `enable`. How `enable` answers is
//! [`TestSshServer::set_enable`]'s ([`EnableMode`]: asking for the secret,
//! or as IOS with no enable password, or with a notice);
//! [`TestSshServer::set_config_pace`] shows the configuration a line at a
//! time, [`TestSshServer::set_config_stall`] pauses it half way through a
//! line; [`TestSshServer::set_shell_start`] replaces each shell's first
//! prompt with pieces sent after pauses (a banner, a log message);
//! [`TestSshServer::set_answer`] replaces the answer to a command;
//! [`TestSshServer::ask_password_at_login`] makes every shell ask
//! [`LOGIN_QUESTION`] in-band before its first prompt.
//! [`TestSshServer::connections_open`] and
//! [`TestSshServer::most_connections_open`] count the connections that
//! opened a session channel, while they last.
//! [`TestSshServer::logins`] counts accepted logins, and
//! [`TestSshServer::refuse_second_channel`] makes the server refuse every
//! session channel after a connection's first.
//!
//! Every server also forwards `direct-tcpip` channels to the address asked
//! for, so it can be a jump host; [`TestSshServer::forwarded`] counts them.
//!
//! Ctrl+C prints [`INTERRUPTED`] and a new prompt, stopping a flood. A flood
//! is sent as fast as the client's SSH window allows, like a device dumping
//! a huge table.
//!
//! The output helpers acknowledge every byte they receive, as the interface
//! does once the terminal has consumed it.
//! `examples/test_ssh_server.rs` runs the same server standalone, for trying
//! the app by hand and for the end-to-end smoke test.
//!
//! Each server has its own random Ed25519 host key. Every server started in
//! the process is trusted in [`known_hosts`], which [`manager`] uses, so
//! tests about something else are not asked about host keys; host-key tests
//! use a `KnownHosts` of their own.
//!
//! [`telnet`] has the telnet server (a scripted device behind real telnet
//! option negotiation); [`serial`] a virtual serial port pair; [`http`] a
//! stand-in for the release server (the update check); [`tcp`] a plain TCP
//! service (a device's second port, for the tunnels' extra ports).
#![allow(dead_code)]

pub mod agent;
pub mod algorithms;
pub mod checksum;
pub mod console;
pub mod credentials;
pub mod forwards;
pub mod ftp_device;
pub mod http;
pub mod jobs;
pub mod keychain;
pub mod line;
pub mod links;
pub mod memory;
pub mod modem;
pub mod processes;
pub mod proxies;
pub mod proxy;
pub mod python;
pub mod raw;
pub mod schedule;
pub mod scp;
pub mod secret_managers;
pub mod security_key;
pub mod serial;
pub mod sftp;
pub mod sftp_device;
pub mod ssh_client;
pub mod tcp;
pub mod telnet;
pub mod tftp;
pub mod tls;
pub mod transfer_programs;
pub mod workspaces;
pub mod x_server;
pub mod zmodem;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use std::sync::OnceLock;

use enodix_core::known_hosts::KnownHosts;
use enodix_core::policy::{Place, Reading};
use enodix_core::session::{
    HostKeyQuestion, Keepalive, LoginPrompt, NegotiatedAlgorithms, OutputOptions, SessionEvent,
    SessionEvents, SessionManager, SessionState, SshAuth, SshTarget, TerminalType,
    DEFAULT_CONNECT_TIMEOUT, DEFAULT_KEEPALIVE_MAX,
};
use russh::client::GexParams;
use russh::kex::dh::groups::{DhGroup, DH_GROUP14, DH_GROUP16};
use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{
    Auth, ChannelOpenHandle, Handler, Msg, Response, Server, Session, VerifiedPublicKey,
};
use russh::{Channel, ChannelId, ChannelOpenFailure, MethodKind, MethodSet, Preferred, Pty};
use tokio::net::{TcpListener, TcpStream};

pub const USERNAME: &str = "engineer";
pub const PASSWORD: &str = "correct horse";

/// A user who logs in with [`PASSWORD`] and then a one-time code.
///
/// After the password method accepts the password, keyboard-interactive
/// asks [`CODE_QUESTION`]. Keyboard-interactive on its own asks
/// [`PASSWORD_QUESTION`] first, then [`CODE_QUESTION`]: two rounds.
pub const OTP_USERNAME: &str = "engineer-otp";
/// A user whose login the server never answers, like a device whose
/// authentication backend hangs.
/// A user whose own key the server does not know: it logs in only with an
/// OpenSSH certificate that [`user_ca`] signed for this name.
pub const CERT_USERNAME: &str = "engineer-cert";
pub const STALLING_USERNAME: &str = "engineer-stalled";
/// A user whose authorized key is a FIDO security key: the
/// `sk-ssh-ed25519@openssh.com` form of the client key (see
/// [`agent::security_key`]), which only a security-key signature proves.
#[allow(dead_code)]
pub const SECURITY_KEY_USERNAME: &str = "engineer-sk";
/// A user who logs in with the client key and then [`PASSWORD`], as with
/// OpenSSH's `AuthenticationMethods publickey,password`: the key is
/// accepted as a first step, and only the password method is offered next.
/// A certificate [`user_ca`] signed for this name is a first step too.
pub const KEY_THEN_PASSWORD_USERNAME: &str = "engineer-key-pw";
/// A user whose keyboard-interactive login asks [`THREE_QUESTIONS`], one
/// round each, in a row; the answers are [`THREE_ANSWERS`].
pub const THREE_QUESTIONS_USERNAME: &str = "engineer-3q";
/// A user whose password method always refuses, while keyboard-interactive
/// asks [`PASSWORD_QUESTION`] and then [`CODE_QUESTION`], as a device whose
/// authentication server answers only over keyboard-interactive (a RADIUS
/// or PAM challenge) does.
pub const INTERACTIVE_ONLY_USERNAME: &str = "engineer-challenge";
/// A user whose password has expired: the password method refuses it, and
/// keyboard-interactive asks [`PASSWORD_QUESTION`] and then
/// [`NEW_PASSWORD_QUESTION`], as PAM does; [`NEW_PASSWORD`] logs in.
pub const EXPIRED_USERNAME: &str = "engineer-expired";
pub const NEW_PASSWORD_QUESTION: &str = "New password: ";
/// The title and instructions of the expired password's round.
pub const EXPIRED_NAME: &str = "Password expired";
pub const EXPIRED_INSTRUCTIONS: &str = "Your password has expired. Choose a new one.";
pub const NEW_PASSWORD: &str = "battery staple";
/// A user whose password method always refuses, while keyboard-interactive
/// asks one question that [`ServerQuirks::ask_first`] sets (by default a
/// hidden [`PASSWORD_QUESTION`]) and logs in on [`PASSWORD`];
/// [`ServerQuirks::interactive_answers`] keeps what was answered.
pub const ASKED_USERNAME: &str = "engineer-asked";
pub const THREE_QUESTIONS: [&str; 3] = ["Site: ", "Password: ", "Token: "];
pub const THREE_ANSWERS: [&str; 3] = ["madrid", PASSWORD, ONE_TIME_CODE];
pub const ONE_TIME_CODE: &str = "424242";
pub const PASSWORD_QUESTION: &str = "Password: ";
pub const CODE_QUESTION: &str = "Verification code: ";
/// The title and instructions of the code round.
pub const CODE_NAME: &str = "Two-factor login";
pub const CODE_INSTRUCTIONS: &str = "Enter the code from your authenticator app.";
pub const PROMPT: &[u8] = b"test-ssh$ ";
/// What the scripted shell's `agent` prints before the number of keys the
/// forwarded agent holds.
pub const AGENT_KEYS: &str = "agent keys: ";

/// The byte a terminal sends for Ctrl+C.
pub const CTRL_C: u8 = 0x03;

/// SGR colour sequences, as a device would send them.
pub const COLOR_OUTPUT: &[u8] = b"\x1b[1;31mdown\x1b[0m \x1b[38;5;46mup\x1b[0m\r\n";

/// What a full-screen program sends: alternate screen, clear, cursor
/// addressing, a UTF-8 box-drawing character, and back to the main screen.
pub const FULLSCREEN_OUTPUT: &[u8] =
    b"\x1b[?1049h\x1b[2J\x1b[H\x1b[5;10H\xe2\x94\x82 top\x1b[?25l\x1b[?25h\x1b[?1049l";

/// What `program` sends: a full-screen program's screen and modes.
pub const PROGRAM_ON: &[u8] = b"\x1b[?1049h\x1b[?2004h\x1b[?1h\x1b[2J\x1b[Hfull screen program\r\n";

/// What `program off` sends: those modes off, back to the main screen.
pub const PROGRAM_OFF: &[u8] = b"\x1b[?1l\x1b[?2004l\x1b[?1049l";

/// One line of `flood` output.
pub const FLOOD_LINE: &[u8] = b"flood flood flood flood flood flood flood\r\n";

/// What a device-mode shell prints before a line it does not know.
pub const UNKNOWN_COMMAND: &str = "% Unknown command: ";

/// The (privileged) prompt of a device-mode shell called `hostname`.
pub fn device_prompt(hostname: &str) -> Vec<u8> {
    format!("{hostname}# ").into_bytes()
}

/// The unprivileged prompt of a device-mode shell called `hostname`.
pub fn unprivileged_prompt(hostname: &str) -> Vec<u8> {
    format!("{hostname}> ").into_bytes()
}

/// What a device-mode shell's `ask <text>` shows after the text, then
/// waits for a line.
pub const CONFIRM: &str = "[confirm]";
/// What a device-mode shell prints, before the line, once `ask` is answered.
pub const CONFIRMED: &str = "confirmed: ";
/// The continuation prompt of a device-mode shell's `multiline`, shown for
/// each line until one that is `.`.
pub const CONTINUE: &[u8] = b"> ";

/// The secret `enable` takes on a device-mode shell.
pub const ENABLE_SECRET: &str = "enable sesame";
/// What `enable` asks on a device-mode shell.
pub const ENABLE_QUESTION: &str = "Password: ";
/// An enable secret a device-mode shell denies at once, back at the
/// unprivileged prompt, without asking again.
pub const DENIED_SECRET: &str = "denied at once";
/// What a device-mode shell prints for [`DENIED_SECRET`].
pub const ACCESS_DENIED: &str = "% Access denied";
/// What a device-mode shell prints after three wrong enable secrets.
pub const BAD_SECRETS: &str = "% Bad secrets";
/// What a device-mode shell with [`EnableMode::NotSet`] prints for
/// `enable`, staying at the unprivileged prompt (as IOS with no enable
/// password).
pub const NO_ENABLE_PASSWORD: &str = "% No password set";
/// What a device-mode shell prints, below a `^` marker line, for `show
/// running-config` at the unprivileged prompt (as IOS).
pub const INVALID_INPUT: &str = "% Invalid input detected at '^' marker.";
/// What a shell asks in-band right after login, before its first prompt,
/// once [`TestSshServer::ask_password_at_login`] is set ([`PASSWORD`]
/// answers it).
pub const LOGIN_QUESTION: &str = "Password: ";

/// How a device-mode shell answers `enable` at its unprivileged prompt.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum EnableMode {
    /// Asks [`ENABLE_QUESTION`] for [`ENABLE_SECRET`].
    #[default]
    Secret,
    /// Prints [`NO_ENABLE_PASSWORD`] and stays unprivileged.
    NotSet,
    /// Prints the text and gives the privileged prompt, asking nothing.
    Notice(String),
}
/// How many lines a device-mode shell shows before [`MORE`] until
/// `terminal length` says otherwise.
pub const PAGE_LENGTH: u32 = 24;
/// What a device-mode shell shows at the end of a page of output.
pub const MORE: &str = " --More-- ";
/// How a device-mode shell wipes [`MORE`] before the next page.
const ERASE_MORE: &[u8] = b"\r\x1b[K";

/// The start of the line of `show running-config` output that changes on
/// every call (EOS's ignored-lines pattern matches it).
pub const CONFIG_TIME: &str = "! Time: ";

/// What a device-mode shell called `hostname`, with the lines `added`
/// configured, shows for `show running-config` (LF line breaks; the device
/// sends CRLF), its `n`th time.
pub fn device_config(hostname: &str, added: &[String], n: u64) -> String {
    let mut text =
        format!("! Command: show running-config\n{CONFIG_TIME}{n}\nhostname {hostname}\n");
    for line in added {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("end\n");
    text
}

/// The line `halt` shows after the line it paused in.
pub const HALT_REST: &str = "rest of the answer";

/// What Ctrl+C prints before the next prompt.
pub const INTERRUPTED: &[u8] = b"^C\r\n";

/// How long a test waits for something the server should send.
pub const WAIT: Duration = Duration::from_secs(10);

/// An address of this computer that nothing else is likely to use (all of
/// 127.0.0.0/8 is its own, on Windows and Linux): for a test that needs a port
/// again after letting go of it. On 127.0.0.1 another test running beside it
/// can be given that port in between (#255).
pub fn own_loopback() -> std::net::IpAddr {
    let [a, b, c] = rand::random::<[u8; 3]>();
    std::net::Ipv4Addr::new(127, a.max(1), b, c.clamp(1, 254)).into()
}

/// The core's folder (`crates/core`), whichever crate's tests include this
/// harness: the shell's do too (#70), from `src-tauri`.
pub fn core_folder() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if env!("CARGO_PKG_NAME") == "enodix-core" {
        manifest.to_path_buf()
    } else {
        manifest.join("../crates/core")
    }
}

/// An RSA client key (OpenSSH format, no passphrase) that the server
/// accepts for [`USERNAME`]. RSA keys are slow to generate, so it is a file.
pub fn rsa_client_key() -> PathBuf {
    core_folder().join("tests/fixtures/keys/rsa_client")
}

/// An RSA client key as [`rsa_client_key`], which no server accepts.
pub fn rsa_stranger_key() -> PathBuf {
    core_folder().join("tests/fixtures/keys/rsa_stranger")
}

/// A DSA host key (OpenSSH format, no passphrase), for servers restricted
/// to `ssh-dss`. A throwaway test key.
pub fn dsa_host_key() -> PathBuf {
    core_folder().join("tests/fixtures/keys/dsa_host")
}

/// The host keys of every test server started in this process.
///
/// Every connection of the harness is made with them, so from here on no
/// login of this process can reach a real security key (#124).
pub fn known_hosts() -> KnownHosts {
    no_policy_here();
    security_key::install();
    static KNOWN_HOSTS: OnceLock<KnownHosts> = OnceLock::new();
    KNOWN_HOSTS.get_or_init(KnownHosts::in_memory).clone()
}

/// Stops the tests on a computer with a policy of its own (#176), with a
/// reason, rather than let them fail one by one: with outdated algorithms
/// forbidden, say, no old device is reached. [`known_hosts`] calls it; a
/// test of something else a policy can forbid calls it itself.
pub fn no_policy_here() {
    static ABSENT: OnceLock<Option<PathBuf>> = OnceLock::new();
    let policy = ABSENT.get_or_init(|| {
        let place = Place::of_this_computer().ok()?;
        let absent = matches!(place.read(), Reading::Absent { .. });
        (!absent).then(|| place.file().to_path_buf())
    });
    if let Some(file) = policy {
        panic!(
            "this computer has a policy ({}): the tests need one without",
            file.display()
        );
    }
}

/// A session manager that trusts every test server's host key.
/// A window's end of a session shown through a relay: each event it is
/// delivered goes to the channel; gone once the receiver is dropped.
#[allow(dead_code)]
pub struct ToChannel(pub tokio::sync::mpsc::UnboundedSender<enodix_core::session::SessionEvent>);

impl enodix_core::session::Consumer for ToChannel {
    fn deliver(
        &mut self,
        event: enodix_core::session::SessionEvent,
    ) -> Result<(), enodix_core::session::ConsumerGone> {
        self.0
            .send(event)
            .map_err(|_| enodix_core::session::ConsumerGone)
    }
}

pub fn manager() -> SessionManager {
    SessionManager::new(known_hosts())
}

/// Like [`manager`], with the given output options.
pub fn manager_with_output_options(options: OutputOptions) -> SessionManager {
    SessionManager::with_output_options(known_hosts(), options)
}

/// What each client of a server sent first, one entry per connection.
type Received = Arc<Mutex<Vec<Arc<Mutex<Vec<u8>>>>>>;

pub struct TestSshServer {
    port: u16,
    task: tokio::task::JoinHandle<()>,
    host_key: PublicKey,
    /// An Ed25519 client key the server accepts for [`USERNAME`].
    client_key: PrivateKey,
    forwarded: Arc<AtomicUsize>,
    /// The first bytes each client sent, one entry per connection.
    received: Received,
    /// How a device-mode shell starts.
    device: Option<Device>,
    open: Arc<OpenConnections>,
    /// How many logins it accepted, and whether it refuses second channels.
    logins: Arc<AtomicUsize>,
    one_channel: Arc<AtomicBool>,
    /// The tasks serving its connections, to cut them.
    serving: Arc<Mutex<Vec<russh::server::Handle>>>,
    /// A duplicate of each socket it accepted whose session is still on,
    /// to sever them.
    accepted: Arc<Mutex<HashMap<usize, std::net::TcpStream>>>,
    /// How it answers a request for the `sftp` subsystem.
    sftp: Arc<Mutex<sftp::SftpMode>>,
    sftp_quirks: Arc<sftp::SftpQuirks>,
    /// How it answers `scp -t` and `scp -f`, and how many run now.
    scp: Arc<Mutex<scp::ScpMode>>,
    scp_running: scp::Running,
    /// Every exec request's command, byte for byte, in order.
    execs: scp::Execs,
    /// How many shells its clients started.
    shells: Arc<AtomicUsize>,
    /// How many agent forwards (`auth-agent-req@openssh.com`) its clients
    /// asked for.
    agent_requests: Arc<AtomicUsize>,
    /// The remote forwards (`tcpip-forward`) its clients asked for.
    remote_forwards: Arc<RemoteForwards>,
    /// How many connections it has now, logged in or not.
    alive: Arc<AtomicUsize>,
    /// How it misbehaves on purpose.
    quirks: Arc<ServerQuirks>,
}

/// A stage of a connection at which a server can misbehave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// When the client tries to log in (password, key or keyboard-interactive).
    Login,
    /// When the logged-in client opens its session channel.
    ChannelOpen,
    /// When the client asks for the shell.
    ShellRequest,
    /// When the client asks for a subsystem (`sftp`).
    Subsystem,
}

/// What a server does at a [`Stage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Misbehaviour {
    /// Drops the connection there.
    Close,
    /// Stops answering anything on that connection, keeping it open.
    Stall,
    /// Takes this long to answer, then goes on (a slow device).
    Pause(Duration),
}

/// How a shell echoes what is typed; see [`ServerQuirks::echo`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EchoStyle {
    /// Every byte as typed.
    #[default]
    Normal,
    /// Nothing at all: a device that does not echo.
    Off,
    /// A `*` for every byte, as a device masking a password does.
    Stars,
    /// A line break after every `n` bytes typed: a terminal width.
    WrapAt(usize),
    /// Blanks are echoed only when something else follows them: a line
    /// editor that shows no trailing blanks.
    TrimBlanks,
    /// A pause of this long after `n` bytes, so that the echo arrives in
    /// two reads.
    PauseAfter(usize, Duration),
}

/// How a test server misbehaves on purpose; see [`TestSshServer::quirks`].
#[derive(Default)]
pub struct ServerQuirks {
    echo: Mutex<EchoStyle>,
    misbehave: Mutex<HashMap<Stage, Misbehaviour>>,
    auth_banner: Mutex<Option<String>>,
    shell_banner: Mutex<Option<Vec<u8>>>,
    input_delay: Mutex<Option<Duration>>,
    refuse_forwarding: AtomicBool,
    /// How long after its connection stands a forwarded channel is
    /// confirmed ([`Self::confirm_forwards_after`]).
    confirm_forwards_after: Mutex<Option<Duration>>,
    /// The most forwarded channels one connection may have open
    /// ([`Self::most_forwards`]).
    most_forwards: Mutex<Option<usize>>,
    /// The forwarded channels open now, by connection.
    forwards_open: Mutex<HashMap<usize, usize>>,
    /// Remote forward requests are never answered
    /// ([`TestSshServer::never_answer_remote_forwards`]).
    hold_remote_forwards: AtomicBool,
    /// The next remote forward request is never answered (the shell's
    /// `remote silent`).
    hold_next_remote_forward: AtomicBool,
    /// A device wipes its `--More--` as IOS does (backspaces, blanks,
    /// backspaces) instead of with an escape sequence.
    ios_erase: AtomicBool,
    print_before_shell_without_end: AtomicBool,
    /// What a connection's second session channel gets no answer to.
    second_channel_unanswered: AtomicBool,
    second_shell_unanswered: AtomicBool,
    /// Login attempts by the password method, and keyboard-interactive
    /// logins started, over all connections.
    password_attempts: AtomicUsize,
    interactive_attempts: AtomicUsize,
    /// Passwords that arrived ([`Self::passwords_sent`]).
    passwords_sent: AtomicUsize,
    /// The password method refuses everyone
    /// ([`Self::refuse_password_method`]).
    refuse_password_method: AtomicBool,
    /// The fingerprint of every public key a client tried to log in with,
    /// in order (a certificate's: the key it certifies).
    keys_tried: Mutex<Vec<String>>,
    /// The algorithm each of those signed with.
    signatures: Mutex<Vec<String>>,
    /// The security keys [`Self::authorize`] lists.
    security_keys: Mutex<Vec<PublicKey>>,
    /// [`ASKED_USERNAME`]'s question, and every answer given to it.
    first_question: Mutex<Option<(String, bool)>>,
    /// The name and instructions of that question ([`Self::ask_first_titled`]).
    first_title: Mutex<Option<(String, String)>>,
    /// How many times that question is asked in its one round
    /// ([`Self::ask_first_times`]); 0 is once.
    first_times: AtomicUsize,
    interactive_answers: Mutex<Vec<String>>,
    /// What the code round asks instead of [`CODE_QUESTION`]
    /// ([`Self::ask_code_as`]).
    code_question: Mutex<Option<String>>,
    /// The group-exchange group sent whatever the client asks (none:
    /// russh's own choice), and the sizes the last client asked for.
    group: Mutex<Option<DhGroup>>,
    asked_group_sizes: Mutex<Option<GroupSizes>>,
    /// What its clients asked X11 forwarding with (#687), in order, and how
    /// it answers.
    x11_asked: Mutex<Vec<X11Asked>>,
    x11_answer: Mutex<X11Answer>,
    /// What the shell's file transfer programs saw (#135, #136).
    transfers: Arc<transfer_programs::Record>,
}

/// What a client asked X11 forwarding with (`x11-req`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X11Asked {
    pub protocol: String,
    /// In hexadecimal.
    pub cookie: String,
    pub screen: u32,
}

/// How a server answers that; see [`ServerQuirks::answer_x11`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum X11Answer {
    #[default]
    Yes,
    No,
    /// Not at all, as a device that knows nothing of it.
    Nothing,
}

/// The group sizes a client asks for in a Diffie-Hellman group exchange,
/// in bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupSizes {
    pub min: usize,
    pub preferred: usize,
    pub max: usize,
}

impl ServerQuirks {
    /// What clients asked X11 forwarding with, on any connection.
    pub fn x11_asked(&self) -> Vec<X11Asked> {
        self.x11_asked.lock().unwrap().clone()
    }

    /// From now on, a client asking for X11 forwarding is answered so.
    pub fn answer_x11(&self, answer: X11Answer) {
        *self.x11_answer.lock().unwrap() = answer;
    }

    /// Whether `key` is one that [`Self::authorize`] lists.
    fn authorizes(&self, key: &PublicKey) -> bool {
        let keys = self.security_keys.lock().unwrap();
        keys.iter().any(|known| known.key_data() == key.key_data())
    }

    /// What each `sz` or `rz` run in a shell saw, once it ended (#135).
    pub fn zmodem_seen(&self) -> Vec<zmodem::ZSeen> {
        self.transfers.zmodem()
    }

    /// What each XMODEM or YMODEM program run in a shell saw, once it
    /// ended (#136).
    pub fn modem_seen(&self) -> Vec<modem::Seen> {
        self.transfers.modem()
    }

    /// From now on, a device-mode shell wipes its [`MORE`] as IOS does:
    /// backspaces, blanks, backspaces.
    pub fn erase_like_ios(&self) {
        self.ios_erase.store(true, Ordering::SeqCst);
    }

    /// How many times a client tried the password method.
    pub fn password_attempts(&self) -> usize {
        self.password_attempts.load(Ordering::SeqCst)
    }

    /// How many passwords came by the password method, whatever the server
    /// then did: those it hung up on at [`Stage::Login`] or has yet to answer
    /// count too.
    pub fn passwords_sent(&self) -> usize {
        self.passwords_sent.load(Ordering::SeqCst)
    }

    /// From now on, the password method refuses everyone, as once a
    /// password was changed: [`USERNAME`] gets in no more, and
    /// [`OTP_USERNAME`] only over keyboard-interactive.
    pub fn refuse_password_method(&self) {
        self.refuse_password_method.store(true, Ordering::SeqCst);
    }

    /// From now on, `key` (a security key's, #124) logs [`USERNAME`] in,
    /// and is [`KEY_THEN_PASSWORD_USERNAME`]'s first step.
    pub fn authorize(&self, key: &PublicKey) {
        self.security_keys.lock().unwrap().push(key.clone());
    }

    /// The fingerprints of the keys clients tried to log in with, in order.
    pub fn keys_tried(&self) -> Vec<String> {
        self.keys_tried.lock().unwrap().clone()
    }

    /// What the keys tried signed with (`ssh-rsa` is RSA with SHA-1).
    pub fn signatures(&self) -> Vec<String> {
        self.signatures.lock().unwrap().clone()
    }

    /// How many keyboard-interactive logins clients started.
    pub fn interactive_attempts(&self) -> usize {
        self.interactive_attempts.load(Ordering::SeqCst)
    }

    /// From now on, [`ASKED_USERNAME`]'s keyboard-interactive login asks
    /// `question` alone, hidden unless `echo`.
    pub fn ask_first(&self, question: &str, echo: bool) {
        *self.first_question.lock().unwrap() = Some((question.to_owned(), echo));
    }

    /// From now on, [`ASKED_USERNAME`]'s keyboard-interactive login asks
    /// `question` alone, titled `name` with `instructions`: a device's
    /// words, whatever they say (#345).
    pub fn ask_first_titled(&self, name: &str, instructions: &str, question: &str, echo: bool) {
        self.ask_first(question, echo);
        *self.first_title.lock().unwrap() = Some((name.to_owned(), instructions.to_owned()));
    }

    /// From now on, [`ASKED_USERNAME`]'s one round asks its question
    /// `times` times over, as a device asking too much at once (#345).
    pub fn ask_first_times(&self, times: usize) {
        self.first_times.store(times, Ordering::SeqCst);
    }

    /// From now on, the round after an accepted password asks `question`,
    /// hidden, with no title; [`ONE_TIME_CODE`] still answers it.
    pub fn ask_code_as(&self, question: &str) {
        *self.code_question.lock().unwrap() = Some(question.to_owned());
    }

    /// The answers [`ASKED_USERNAME`]'s question got, oldest first; taken.
    pub fn interactive_answers(&self) -> Vec<String> {
        std::mem::take(&mut *self.interactive_answers.lock().unwrap())
    }

    /// From now on, a group exchange gets `group`, whatever size the
    /// client asked for: a device whose moduli are all of that size (only
    /// 2048 bits, or 1024 on old equipment).
    pub fn send_group(&self, group: DhGroup) {
        *self.group.lock().unwrap() = Some(group);
    }

    /// The group sizes the last client to start a group exchange asked
    /// for.
    pub fn asked_group_sizes(&self) -> Option<GroupSizes> {
        *self.asked_group_sizes.lock().unwrap()
    }

    /// From now on, shells echo what is typed in this style.
    pub fn echo(&self, style: EchoStyle) {
        *self.echo.lock().unwrap() = style;
    }

    /// From now on, the server refuses to forward connections, as a jump
    /// host whose administrator does not allow it (`AllowTcpForwarding
    /// no`).
    pub fn refuse_forwarding(&self) {
        self.refuse_forwarding.store(true, Ordering::SeqCst);
    }

    /// Confirms the channels it forwards only `after` a while, as a busy
    /// bastion does.
    pub fn confirm_forwards_after(&self, after: Duration) {
        *self.confirm_forwards_after.lock().unwrap() = Some(after);
    }

    /// Lets each connection have at most `most` forwarded channels open, as
    /// `MaxSessions` of some servers does.
    pub fn most_forwards(&self, most: usize) {
        *self.most_forwards.lock().unwrap() = Some(most);
    }

    /// How many forwarded channels are open now, over all connections.
    pub fn forwards_open(&self) -> usize {
        self.forwards_open.lock().unwrap().values().sum()
    }

    /// From now on, every connection misbehaves as `how` at `stage`.
    pub fn misbehave_at(&self, stage: Stage, how: Misbehaviour) {
        self.misbehave.lock().unwrap().insert(stage, how);
    }

    /// From now on, every connection takes `pause` to answer at `stage`.
    pub fn pause_at(&self, stage: Stage, pause: Duration) {
        self.misbehave_at(stage, Misbehaviour::Pause(pause));
    }

    /// From now on, the server sends `banner` before the login (the SSH
    /// authentication banner, a legal warning on most devices).
    pub fn auth_banner(&self, banner: &str) {
        *self.auth_banner.lock().unwrap() = Some(banner.to_owned());
    }

    /// From now on, a shell prints `output` before the server confirms it
    /// (as some devices print their banner).
    pub fn output_before_shell(&self, output: &[u8]) {
        *self.shell_banner.lock().unwrap() = Some(output.to_vec());
    }

    /// From now on, a shell prints without end and is never confirmed:
    /// each piece waits for room in the client's window, as a device
    /// flooding its channel before the confirmation would.
    pub fn print_before_shell_without_end(&self) {
        self.print_before_shell_without_end
            .store(true, Ordering::SeqCst);
    }

    /// From now on, session channels after a connection's first are neither
    /// opened nor refused.
    pub fn ignore_second_channel(&self) {
        self.second_channel_unanswered.store(true, Ordering::SeqCst);
    }

    /// From now on, session channels after a connection's first open, but
    /// their shell is neither started nor refused.
    pub fn ignore_second_shell(&self) {
        self.second_shell_unanswered.store(true, Ordering::SeqCst);
    }

    /// From now on, the server takes `delay` over every piece of input it
    /// reads, its whole connection waiting meanwhile: a slow device.
    pub fn read_input_slowly(&self, delay: Duration) {
        *self.input_delay.lock().unwrap() = Some(delay);
    }

    /// What to do at `stage`, if anything.
    async fn at(&self, stage: Stage) -> Result<(), russh::Error> {
        let misbehaviour = self.misbehave.lock().unwrap().get(&stage).copied();
        match misbehaviour {
            Some(Misbehaviour::Close) => Err(russh::Error::Disconnect),
            Some(Misbehaviour::Stall) => std::future::pending().await,
            Some(Misbehaviour::Pause(pause)) => {
                tokio::time::sleep(pause).await;
                Ok(())
            }
            None => Ok(()),
        }
    }
}

/// Changes a test server's russh configuration before it starts.
pub type Tune = Box<dyn FnOnce(&mut russh::server::Config) + Send>;

/// How a device-mode shell starts.
#[derive(Debug, Clone)]
struct Device {
    hostname: String,
    /// Whether it starts at the privileged prompt.
    privileged: bool,
    /// Its configuration: the lines `configure` added, shared by every
    /// connection (and kept when the host key is replaced).
    config: Arc<Mutex<Vec<String>>>,
    /// How many times `show running-config` ran.
    shown: Arc<AtomicU64>,
    /// A line shown above every prompt, as SR Linux's
    /// `--{ running }--[  ]--`.
    banner: Arc<Mutex<Option<String>>>,
    /// How `enable` answers at the unprivileged prompt.
    enable: Arc<Mutex<EnableMode>>,
    /// The time between the lines of `show running-config` (none: all at
    /// once).
    config_pace: Arc<Mutex<Option<Duration>>>,
    /// Whether each shell asks [`LOGIN_QUESTION`] before its first prompt,
    /// and every line typed at that question.
    login_question: Arc<AtomicBool>,
    typed_at_login: Arc<Mutex<Vec<String>>>,
    /// Whether the enable question echoes what is typed at it (a console
    /// that does: the secret shows).
    echo_secret: Arc<AtomicBool>,
    /// A configured line after which `show running-config` says nothing
    /// for a while, before that line's break.
    config_stall: Arc<Mutex<Option<(String, Duration)>>>,
    /// What every shell shows in place of its first prompt.
    shell_start: Arc<Mutex<Option<Pieces>>>,
    /// The start of a line typed, and what such a line shows whatever it
    /// would do; the latest that matches counts.
    answers: Arc<Mutex<Vec<(String, String)>>>,
}

/// Output in pieces, each sent after its pause.
type Pieces = Vec<(Duration, Vec<u8>)>;

/// The connections that opened a session channel, while they last.
#[derive(Default)]
struct OpenConnections {
    now: AtomicUsize,
    most: AtomicUsize,
}

impl OpenConnections {
    fn opened(&self) {
        let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
    }

    fn closed(&self) {
        self.now.fetch_sub(1, Ordering::SeqCst);
    }
}

impl TestSshServer {
    /// Starts a server on a free loopback port.
    pub async fn start() -> Self {
        Self::start_on(0).await
    }

    /// Starts a server on a free loopback port whose shell runs in device
    /// mode as `hostname` (see the module documentation).
    pub async fn start_device(hostname: &str) -> Self {
        Self::start_device_on(0, hostname).await
    }

    /// [`Self::start_device`] on the given loopback port.
    pub async fn start_device_on(port: u16, hostname: &str) -> Self {
        let device = Device::new(hostname, true);
        Self::start_with(port, None, Preferred::default(), Some(device)).await
    }

    /// Like [`Self::start_device`], but the shell starts at the
    /// unprivileged prompt ([`unprivileged_prompt`]): `enable` with
    /// [`ENABLE_SECRET`] gives the privileged one.
    pub async fn start_unprivileged_device(hostname: &str) -> Self {
        Self::start_unprivileged_device_on(0, hostname).await
    }

    /// [`Self::start_unprivileged_device`] on the given loopback port.
    pub async fn start_unprivileged_device_on(port: u16, hostname: &str) -> Self {
        let device = Device::new(hostname, false);
        Self::start_with(port, None, Preferred::default(), Some(device)).await
    }

    /// Starts a server on a free loopback port that offers only `methods`
    /// at first (as a device that only takes keyboard-interactive does).
    pub async fn start_offering(methods: &[MethodKind]) -> Self {
        Self::start_with(
            0,
            Some(MethodSet::from(methods)),
            Preferred::default(),
            None,
        )
        .await
    }

    /// Starts a server on a free loopback port that offers only the
    /// algorithms in `preferred`, as an old device does. Its host key has
    /// the type of `preferred.key`'s first entry (Ed25519, RSA or DSA).
    pub async fn start_with_algorithms(preferred: Preferred) -> Self {
        Self::start_with(0, None, preferred, None).await
    }

    /// An old device: [`Self::start_with_algorithms`] whose shell runs in
    /// device mode as `hostname`.
    pub async fn start_device_with_algorithms(hostname: &str, preferred: Preferred) -> Self {
        Self::start_with(0, None, preferred, Some(Device::new(hostname, true))).await
    }

    /// [`Self::start_device_with_algorithms`] that takes at most `window`
    /// bytes on a channel before it has worked through them.
    #[allow(dead_code)]
    pub async fn start_small_device(hostname: &str, preferred: Preferred, window: u32) -> Self {
        let device = Some(Device::new(hostname, true));
        let tune: Tune = Box::new(move |config| {
            config.window_size = window;
            config.maximum_packet_size = window.min(config.maximum_packet_size);
        });
        Self::start_configured(0, None, preferred, device, Some(tune)).await
    }

    /// [`Self::start_with_algorithms`] on the given loopback port.
    pub async fn start_on_with_algorithms(port: u16, preferred: Preferred) -> Self {
        Self::start_with(port, None, preferred, None).await
    }

    /// What the last client to connect offered in its key-exchange init.
    pub fn client_offer(&self) -> Option<algorithms::Offer> {
        let received = self.received.lock().unwrap();
        let last = received.last()?.lock().unwrap();
        algorithms::parse_offer(&last)
    }

    /// What each client to connect so far offered, oldest first.
    pub fn client_offers(&self) -> Vec<algorithms::Offer> {
        let received = self.received.lock().unwrap();
        received
            .iter()
            .filter_map(|bytes| algorithms::parse_offer(&bytes.lock().unwrap()))
            .collect()
    }

    /// The Ed25519 client key the server accepts for [`USERNAME`].
    pub fn client_key(&self) -> &PrivateKey {
        &self.client_key
    }

    /// Writes the Ed25519 client key the server accepts to `file`, in
    /// OpenSSH format, encrypted with `passphrase` if one is given.
    pub fn write_client_key(&self, file: &std::path::Path, passphrase: Option<&str>) {
        let key = match passphrase {
            Some(passphrase) => self
                .client_key
                .encrypt(&mut rand::rng(), passphrase)
                .unwrap(),
            None => self.client_key.clone(),
        };
        let text = key
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap();
        std::fs::write(file, text.as_bytes()).unwrap();
    }

    /// The server's host key.
    pub fn host_key(&self) -> &PublicKey {
        &self.host_key
    }

    /// How many agent forwards its clients asked for, on any connection.
    #[allow(dead_code)]
    pub fn agent_requests(&self) -> usize {
        self.agent_requests.load(Ordering::SeqCst)
    }

    /// Stops this server and starts another on the same port, with a new
    /// host key (and new client keys), as when a device is replaced. The
    /// shell keeps its mode.
    pub async fn replace_with_new_host_key(&mut self) {
        self.task.abort();
        // The listener is closed once the task has ended.
        let _ = (&mut self.task).await;
        let device = self.device.clone();
        *self = Self::start_with(self.port, None, Preferred::default(), device).await;
    }

    /// Starts a server on the given loopback port (0 picks a free one).
    pub async fn start_on(port: u16) -> Self {
        Self::start_with(port, None, Preferred::default(), None).await
    }

    /// Starts a server on a free loopback port whose russh configuration
    /// `tune` changes (its rekeying limits, its inactivity timeout, ...).
    pub async fn start_tuned(
        tune: impl FnOnce(&mut russh::server::Config) + Send + 'static,
    ) -> Self {
        Self::start_configured(0, None, Preferred::default(), None, Some(Box::new(tune))).await
    }

    /// How the server misbehaves on purpose (it behaves until told).
    pub fn quirks(&self) -> &ServerQuirks {
        &self.quirks
    }

    async fn start_with(
        port: u16,
        methods: Option<MethodSet>,
        preferred: Preferred,
        device: Option<Device>,
    ) -> Self {
        Self::start_configured(port, methods, preferred, device, None).await
    }

    async fn start_configured(
        port: u16,
        methods: Option<MethodSet>,
        preferred: Preferred,
        device: Option<Device>,
        tune: Option<Tune>,
    ) -> Self {
        let client_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let rsa_key = russh::keys::load_secret_key(rsa_client_key(), None).unwrap();
        let authorized_keys = Arc::new(vec![
            client_key.public_key().clone(),
            rsa_key.public_key().clone(),
        ]);
        let host_key = match preferred.key.first() {
            Some(Algorithm::Rsa { .. }) => {
                russh::keys::load_secret_key(rsa_client_key(), None).unwrap()
            }
            Some(Algorithm::Dsa) => russh::keys::load_secret_key(dsa_host_key(), None).unwrap(),
            _ => PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap(),
        };
        let defaults = russh::server::Config::default();
        let mut config = russh::server::Config {
            methods: methods.unwrap_or(defaults.methods.clone()),
            auth_rejection_time: Duration::ZERO,
            // A small receive window, as on network devices: input larger
            // than this has to wait for the server to make room.
            window_size: 16 * 1024,
            // russh reads a connection in one loop, which waits while a
            // channel's queue is full. SFTP asks far ahead, so with two files
            // on their way the usual 100 messages fill up, and the loop never
            // reads that the client took the answers: both stand still.
            channel_buffer_size: 100_000,
            keys: vec![host_key.clone()],
            preferred,
            ..defaults
        };
        if let Some(tune) = tune {
            tune(&mut config);
        }
        let config = Arc::new(config);
        let quirks = Arc::<ServerQuirks>::default();
        let listener = match take_closed_port(port) {
            Some(listener) => listener,
            None => TcpListener::bind(("127.0.0.1", port)).await.unwrap(),
        };
        let port = listener.local_addr().unwrap().port();
        known_hosts()
            .remember("127.0.0.1", port, host_key.public_key())
            .unwrap();
        let forwarded = Arc::new(AtomicUsize::new(0));
        let received = Received::default();
        let counter = forwarded.clone();
        let connections = received.clone();
        let open = Arc::<OpenConnections>::default();
        let logins = Arc::<AtomicUsize>::default();
        let one_channel = Arc::<AtomicBool>::default();
        let serving = Arc::<Mutex<Vec<russh::server::Handle>>>::default();
        let tasks = serving.clone();
        let accepted = Arc::<Mutex<HashMap<usize, std::net::TcpStream>>>::default();
        let sockets = accepted.clone();
        let sftp = Arc::<Mutex<sftp::SftpMode>>::default();
        let sftp_quirks = Arc::<sftp::SftpQuirks>::default();
        let scp = Arc::<Mutex<scp::ScpMode>>::default();
        let scp_running = scp::Running::default();
        let execs = scp::Execs::default();
        let shells = Arc::<AtomicUsize>::default();
        let agent_requests = Arc::<AtomicUsize>::default();
        let remote_forwards = Arc::<RemoteForwards>::default();
        let alive = Arc::<AtomicUsize>::default();
        let mut server = ScriptedServer {
            authorized_keys,
            forwarded: counter,
            device: device.clone(),
            open: open.clone(),
            logins: logins.clone(),
            one_channel: one_channel.clone(),
            sftp: sftp.clone(),
            sftp_quirks: sftp_quirks.clone(),
            sftp_serving: SftpServing::default(),
            scp: scp.clone(),
            scp_running: scp_running.clone(),
            execs: execs.clone(),
            shells: shells.clone(),
            agent_requests: agent_requests.clone(),
            remote_forwards: remote_forwards.clone(),
            alive: alive.clone(),
            quirks: quirks.clone(),
        };
        let task = tokio::spawn(async move {
            // `run_on_socket`, but keeping what each client sends first.
            let mut accepted_total = 0;
            while let Ok((socket, address)) = listener.accept().await {
                let _ = socket.set_nodelay(true);
                // A duplicate of the socket, to sever it from outside. It
                // is dropped when the session ends: held, it would keep
                // the connection open after the server closed its side.
                let number = accepted_total;
                accepted_total += 1;
                let socket = match socket.into_std() {
                    Ok(socket) => {
                        if let Ok(duplicate) = socket.try_clone() {
                            sockets.lock().unwrap().insert(number, duplicate);
                        }
                        TcpStream::from_std(socket).unwrap()
                    }
                    Err(_) => continue,
                };
                let sockets = sockets.clone();
                let bytes = Arc::<Mutex<Vec<u8>>>::default();
                connections.lock().unwrap().push(bytes.clone());
                let handler = server.new_client(Some(address));
                let config = config.clone();
                let tasks = tasks.clone();
                tokio::spawn(async move {
                    let stream = algorithms::Recording::new(socket, bytes);
                    if let Ok(session) = russh::server::run_stream(config, stream, handler).await {
                        tasks.lock().unwrap().push(session.handle());
                        let _ = session.await;
                    }
                    sockets.lock().unwrap().remove(&number);
                });
            }
        });
        Self {
            port,
            task,
            host_key: host_key.public_key().clone(),
            client_key,
            forwarded,
            received,
            device,
            open,
            logins,
            one_channel,
            serving,
            accepted,
            sftp,
            sftp_quirks,
            scp,
            scp_running,
            execs,
            shells,
            agent_requests,
            remote_forwards,
            alive,
            quirks,
        }
    }

    /// From now on, serves `folder` over SFTP (see [`sftp`]).
    pub fn serve_sftp(&self, folder: &std::path::Path) {
        *self.sftp.lock().unwrap() = sftp::SftpMode::Serve(folder.to_path_buf());
    }

    /// How its SFTP side misbehaves (see [`sftp::SftpQuirks`]).
    pub fn sftp_quirks(&self) -> &sftp::SftpQuirks {
        &self.sftp_quirks
    }

    /// From now on, accepts the `sftp` subsystem and says nothing on it.
    pub fn start_no_sftp(&self) {
        *self.sftp.lock().unwrap() = sftp::SftpMode::Silent;
    }

    /// From now on, refuses the `sftp` subsystem (the default).
    pub fn refuse_sftp(&self) {
        *self.sftp.lock().unwrap() = sftp::SftpMode::Refuse;
    }

    /// From now on, serves `folder` over SCP (see [`scp`]), with no quirks.
    pub fn serve_scp(&self, folder: &std::path::Path) {
        let mut mode = self.scp.lock().unwrap();
        mode.root = Some(folder.to_path_buf());
        mode.quirks = Vec::new();
        mode.header_name = None;
        mode.fetch_preamble = None;
        mode.stderr_flood = None;
    }

    /// From now on, an exec request that is not `scp` is answered as a
    /// device answers its checksum command for a file in `folder`, as
    /// `answer` says (#166). Call it after [`Self::serve_scp`].
    pub fn serve_checksums(&self, folder: &std::path::Path, answer: checksum::Answer) {
        self.scp.lock().unwrap().checks = Some(checksum::CheckMode {
            root: folder.to_path_buf(),
            answer,
        });
    }

    /// From now on, the command line `command` prints `answer`, as IOS-XE
    /// answers `dir` (#689). Call it after [`Self::serve_scp`].
    pub fn answer_command(&self, command: &str, answer: &str) {
        let mut mode = self.scp.lock().unwrap();
        mode.answers.retain(|(line, _)| line != command);
        mode.answers.push((command.into(), answer.into()));
    }

    /// From now on, a fetch's header names the file `name`, whatever it
    /// is called (a device naming it as it likes).
    pub fn scp_header_name(&self, name: &str) {
        self.scp.lock().unwrap().header_name = Some(name.to_owned());
    }

    /// From now on, a fetch sends `bytes` before the file's header instead
    /// of its time line (a hostile device, #347); `None` goes back to the
    /// time line.
    pub fn scp_fetch_preamble(&self, bytes: Option<Vec<u8>>) {
        self.scp.lock().unwrap().fetch_preamble = bytes;
    }

    /// From now on, every SCP command is answered with `bytes` bytes on
    /// stderr and nothing else (`None`: as before).
    pub fn scp_stderr_flood(&self, bytes: Option<usize>) {
        self.scp.lock().unwrap().stderr_flood = bytes;
    }

    /// Every exec request's command line its clients sent, byte for byte,
    /// in order (refused ones included).
    pub fn exec_commands(&self) -> Vec<Vec<u8>> {
        self.execs.lock().unwrap().clone()
    }

    /// From now on, SCP also behaves as `quirk` says.
    pub fn scp_quirk(&self, quirk: scp::ScpQuirk) {
        self.scp.lock().unwrap().quirks.push(quirk);
    }

    /// How many SCP transfers are running on the server now.
    pub fn scp_running(&self) -> usize {
        self.scp_running.load(Ordering::SeqCst)
    }

    /// From now on, accepts the `sftp` subsystem and closes the channel at
    /// once, before SFTP's first reply, and keeps the connection (cEOS for
    /// an account below privilege 15; IOS-XE also ends the connection:
    /// [`Self::close_sftp_and_hang_up`]).
    pub fn close_sftp_at_once(&self) {
        *self.sftp.lock().unwrap() = sftp::SftpMode::CloseAtOnce;
    }

    /// From now on, accepts the `sftp` subsystem, closes the channel at
    /// once and then the whole connection, as IOS-XE really does: by the
    /// time a client looks at why SFTP did not start, the connection is
    /// gone too.
    pub fn close_sftp_and_hang_up(&self) {
        *self.sftp.lock().unwrap() = sftp::SftpMode::CloseAndHangUp;
    }
    /// The remote forwards its clients have asked for and not cancelled,
    /// as address and port (the port it gave, for 0), on any connection.
    #[allow(dead_code)]
    pub fn remote_forwards(&self) -> Vec<(String, u32)> {
        self.remote_forwards.active.lock().unwrap().clone()
    }

    /// How many times its clients have told it to listen no more for a
    /// remote forward, ever.
    #[allow(dead_code)]
    pub fn remote_forward_cancels(&self) -> usize {
        self.remote_forwards.cancelled.load(Ordering::SeqCst)
    }

    /// How many remote forwards its clients have asked for, ever.
    #[allow(dead_code)]
    pub fn remote_forward_requests(&self) -> usize {
        self.remote_forwards.asked.load(Ordering::SeqCst)
    }

    /// Opens a `forwarded-tcpip` channel to the client of its latest
    /// connection, as a device does for a connection it took on `address`
    /// port `port` for a remote forward: whether or not the client asked
    /// for one there.
    #[allow(dead_code)]
    pub async fn open_forwarded(
        &self,
        address: &str,
        port: u32,
    ) -> Result<Channel<russh::server::Msg>, russh::Error> {
        let handle = self
            .serving
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("a client is connected");
        handle
            .channel_open_forwarded_tcpip(address, port, "198.51.100.7", 40123)
            .await
    }

    /// The client of its latest connection, to open channels to as a
    /// device can: whether or not the client asked for any.
    #[allow(dead_code)]
    pub fn client(&self) -> russh::server::Handle {
        let serving = self.serving.lock().unwrap();
        serving.last().cloned().expect("a client is connected")
    }

    /// Opens an agent channel (`auth-agent@openssh.com`) to the client of
    /// its latest connection, as a device does to use the client's SSH
    /// agent: whether or not the client forwards one.
    #[allow(dead_code)]
    pub async fn open_agent(&self) -> Result<Channel<russh::server::Msg>, russh::Error> {
        let handle = self
            .serving
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("a client is connected");
        handle.channel_open_agent().await
    }

    /// From now on, a request for a remote forward is counted
    /// ([`Self::remote_forward_requests`]) and never answered, and nor is
    /// anything its connection sends after it, until
    /// [`Self::answer_remote_forwards`].
    #[allow(dead_code)]
    pub fn never_answer_remote_forwards(&self) {
        self.quirks
            .hold_remote_forwards
            .store(true, Ordering::SeqCst);
    }

    /// Answers the requests for remote forwards again, the ones that wait
    /// included, and then what came after them.
    #[allow(dead_code)]
    pub fn answer_remote_forwards(&self) {
        self.quirks
            .hold_remote_forwards
            .store(false, Ordering::SeqCst);
    }

    /// How many shells its clients have asked for.
    pub fn shell_requests(&self) -> usize {
        self.shells.load(Ordering::SeqCst)
    }

    /// How many connections it has now (from accepting one until it ends),
    /// whatever they opened.
    pub fn connections_alive(&self) -> usize {
        self.alive.load(Ordering::SeqCst)
    }

    /// Lets go of what it keeps of the connections made to it so far (what
    /// [`Self::client_offer`] reads, the handles [`Self::cut_connections`]
    /// cuts them by), for a test that measures the memory the core keeps.
    pub fn forget_connections(&self) {
        self.received.lock().unwrap().clear();
        self.serving.lock().unwrap().clear();
    }

    /// Cuts every connection made to it so far (their sockets close), as
    /// when the server goes down; it still accepts new ones.
    pub async fn cut_connections(&self) {
        let handles: Vec<_> = self.serving.lock().unwrap().drain(..).collect();
        for handle in handles {
            let _ = handle
                .disconnect(
                    russh::Disconnect::ByApplication,
                    "going down".into(),
                    "en".into(),
                )
                .await;
        }
    }

    /// Severs every connection made to it so far, without a word: their
    /// sockets are shut down, as when the network between goes. Unlike
    /// [`Self::cut_connections`], this works when the server's side of a
    /// connection is stuck (a channel nobody reads).
    pub fn sever_connections(&self) {
        let sockets: Vec<_> = self.accepted.lock().unwrap().drain().collect();
        for (_, socket) in sockets {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
    }

    /// How many logins this server has accepted (each connection logs in
    /// at most once).
    pub fn logins(&self) -> usize {
        self.logins.load(Ordering::SeqCst)
    }

    /// From now on, refuses every session channel after a connection's
    /// first (as devices that allow one shell per connection do).
    pub fn refuse_second_channel(&self) {
        self.one_channel.store(true, Ordering::SeqCst);
    }

    /// The prompt its shell starts with: [`PROMPT`], or a device's.
    pub fn prompt(&self) -> Vec<u8> {
        let privileged = self.device.as_ref().is_none_or(|d| d.privileged);
        prompt_for(&self.device, privileged)
    }

    /// How many connections to this server have a session channel open (a
    /// shell) now: from their first session channel until they end.
    pub fn connections_open(&self) -> usize {
        self.open.now.load(Ordering::SeqCst)
    }

    /// The most connections [`Self::connections_open`] has counted at once.
    pub fn most_connections_open(&self) -> usize {
        self.open.most.load(Ordering::SeqCst)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// From now on, a device-mode server shows a blank line and `banner`
    /// above every prompt (a two-line prompt, as SR Linux's).
    pub fn set_prompt_banner(&self, banner: &str) {
        let device = self.device.as_ref().expect("a device-mode server");
        *device.banner.lock().unwrap() = Some(banner.to_string());
    }

    /// From now on, a device-mode server answers `enable` at its
    /// unprivileged prompt as `mode` says.
    pub fn set_enable(&self, mode: EnableMode) {
        let device = self.device.as_ref().expect("a device-mode server");
        *device.enable.lock().unwrap() = mode;
    }

    /// From now on, a device-mode server shows `show running-config` one
    /// line every `pace`, as a large configuration over a slow link.
    pub fn set_config_pace(&self, pace: Duration) {
        let device = self.device.as_ref().expect("a device-mode server");
        *device.config_pace.lock().unwrap() = Some(pace);
    }

    /// From now on, a device-mode server's `show running-config` says
    /// nothing for `pause` right after the configured line `line`, before
    /// its line break (a device building a large configuration, or a slow
    /// link, half way through a line).
    pub fn set_config_stall(&self, line: &str, pause: Duration) {
        let device = self.device.as_ref().expect("a device-mode server");
        *device.config_stall.lock().unwrap() = Some((line.to_string(), pause));
    }

    /// From now on, a device-mode server only shows `text` (LF line breaks)
    /// for every line typed that starts with `command`, and does nothing
    /// else: a device that refuses it (every line for an empty one).
    pub fn set_answer(&self, command: &str, text: &str) {
        let device = self.device.as_ref().expect("a device-mode server");
        let answer = (command.to_string(), text.replace('\n', "\r\n"));
        device.answers.lock().unwrap().push(answer);
    }

    /// From now on, every shell of a device-mode server shows `pieces`, each
    /// after its pause, in place of its first prompt (a login banner, a log
    /// message after the prompt): the last piece should end with
    /// [`Self::prompt`].
    pub fn set_shell_start(&self, pieces: Pieces) {
        let device = self.device.as_ref().expect("a device-mode server");
        *device.shell_start.lock().unwrap() = Some(pieces);
    }

    /// From now on, every shell of a device-mode server asks
    /// [`LOGIN_QUESTION`] in-band before its first prompt (as a device or
    /// console server with a second login), until [`PASSWORD`] is typed.
    pub fn ask_password_at_login(&self) {
        let device = self.device.as_ref().expect("a device-mode server");
        device.login_question.store(true, Ordering::SeqCst);
    }

    /// From now on, the enable question echoes what is typed at it.
    pub fn echo_enable_secret(&self) {
        if let Some(device) = &self.device {
            device.echo_secret.store(true, Ordering::SeqCst);
        }
    }

    /// Every line typed at [`LOGIN_QUESTION`] so far.
    pub fn typed_at_login(&self) -> Vec<String> {
        let device = self.device.as_ref().expect("a device-mode server");
        device.typed_at_login.lock().unwrap().clone()
    }

    /// Adds `line` to a device-mode server's configuration, as `configure
    /// <line>` does.
    pub fn configure(&self, line: &str) {
        let device = self.device.as_ref().expect("a device-mode server");
        device.config.lock().unwrap().push(line.to_string());
    }

    /// What a device-mode server would show for its `n`th `show
    /// running-config` now, as plain text with LF line breaks.
    pub fn running_config(&self, n: u64) -> String {
        let device = self.device.as_ref().expect("a device-mode server");
        device_config(&device.hostname, &device.config.lock().unwrap(), n)
    }

    /// How many connections clients have made to this server.
    pub fn connections(&self) -> usize {
        self.received.lock().unwrap().len()
    }

    /// How many connections clients have opened through this server, as
    /// through a jump host (`direct-tcpip` channels it forwarded).
    pub fn forwarded(&self) -> usize {
        self.forwarded.load(Ordering::Relaxed)
    }

    /// A target that logs in to this server successfully.
    pub fn target(&self) -> SshTarget {
        target_at("127.0.0.1", self.port)
    }
}

impl Drop for TestSshServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A loopback port where connections are accepted and then left without a
/// word, like a device whose SSH server hangs. Stops listening when dropped.
pub struct SilentServer {
    port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl SilentServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });
        Self { port, task }
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for SilentServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A loopback port where a TCP connection is never made, as at an address
/// whose device is down behind a firewall that drops the SYN (#140): a
/// listener that never accepts, its backlog filled by a connection of its
/// own, so the system leaves further connection requests unanswered.
/// Linux drops them; Windows refuses them, but only after about 2 s of
/// retries, so a connect timeout well below that (1 s) sees the silence.
pub struct UnansweringPort {
    port: u16,
    _listener: tokio::net::TcpListener,
    _filling: Vec<tokio::net::TcpStream>,
}

impl UnansweringPort {
    pub async fn start() -> Self {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
        let listener = socket.listen(1).unwrap();
        let address = listener.local_addr().unwrap();
        // Connect until one is not answered: the backlog is full then
        // (how many it takes is the system's choice).
        let mut filling = Vec::new();
        for _ in 0..64 {
            let attempt =
                tokio::time::timeout(Duration::from_millis(200), TcpStream::connect(address)).await;
            match attempt {
                Ok(Ok(connection)) => filling.push(connection),
                Ok(Err(error)) => panic!("filling the backlog: {error}"),
                Err(_) => {
                    return Self {
                        port: address.port(),
                        _listener: listener,
                        _filling: filling,
                    }
                }
            }
        }
        panic!("the backlog of a listener never filled");
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

/// A loopback port where every connection is closed as soon as it is
/// accepted, before the SSH banner: a device with all its lines in use.
/// Stops listening when dropped.
pub struct HangUpServer {
    port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl HangUpServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });
        Self { port, task }
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for HangUpServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A loopback port nothing listens on, and that nothing else can take: a
/// connection to it is refused for as long as the test process lives.
///
/// Binding port 0, reading the port and dropping the listener leaves the port
/// free for any other test or program to bind before the connection is made,
/// and the connection then succeeds (the flaky `jump_hosts.rs` and
/// `update_check.rs` failures, #186). Here the socket is bound and kept, and
/// never made to listen: the system refuses connections to it and gives its
/// port to nobody else. Always get such a port from here.
pub async fn closed_port() -> u16 {
    unlistened_port()
}

/// [`closed_port`] for a test that is not async.
pub fn unlistened_port() -> u16 {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP)).unwrap();
    socket
        .bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into())
        .unwrap();
    let port = socket
        .local_addr()
        .unwrap()
        .as_socket()
        .expect("an IP address")
        .port();
    held_ports().lock().unwrap().insert(port, socket);
    port
}

/// The sockets [`closed_port`] keeps, by port.
fn held_ports() -> &'static Mutex<HashMap<u16, socket2::Socket>> {
    static HELD: OnceLock<Mutex<HashMap<u16, socket2::Socket>>> = OnceLock::new();
    HELD.get_or_init(Mutex::default)
}

/// The listener for a port [`closed_port`] gave, for a test in which "the
/// device comes up on that port" later: a server started on a port
/// (`start_on`) takes over the held socket and listens on it, so the port is
/// never free in between. `None` for any other port.
fn take_closed_port(port: u16) -> Option<tokio::net::TcpListener> {
    let socket = held_ports().lock().unwrap().remove(&port)?;
    socket.listen(1024).unwrap();
    socket.set_nonblocking(true).unwrap();
    Some(tokio::net::TcpListener::from_std(std::net::TcpListener::from(socket)).unwrap())
}

/// A target that logs in as [`USERNAME`] with [`PASSWORD`] at `host:port`,
/// with the default connect timeout.
pub fn target_at(host: &str, port: u16) -> SshTarget {
    SshTarget {
        host: host.into(),
        port,
        username: USERNAME.into(),
        auth: SshAuth::Password(PASSWORD.into()),
        jump_hosts: Vec::new(),
        legacy_crypto: false,
        agent_forwarding: false,
        x11_forwarding: None,
        connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        keepalive: Keepalive::PerConnectTimeout,
        keepalive_max: DEFAULT_KEEPALIVE_MAX,
        anti_idle: None,
        terminal_type: TerminalType::default(),
        proxy: None,
    }
}

struct ScriptedServer {
    authorized_keys: Arc<Vec<PublicKey>>,
    forwarded: Arc<AtomicUsize>,
    device: Option<Device>,
    open: Arc<OpenConnections>,
    logins: Arc<AtomicUsize>,
    one_channel: Arc<AtomicBool>,
    sftp: Arc<Mutex<sftp::SftpMode>>,
    sftp_quirks: Arc<sftp::SftpQuirks>,
    sftp_serving: SftpServing,
    scp: Arc<Mutex<scp::ScpMode>>,
    scp_running: scp::Running,
    execs: scp::Execs,
    shells: Arc<AtomicUsize>,
    agent_requests: Arc<AtomicUsize>,
    remote_forwards: Arc<RemoteForwards>,
    alive: Arc<AtomicUsize>,
    quirks: Arc<ServerQuirks>,
}

/// A forwarded channel, counted in [`ServerQuirks::forwards_open`] until
/// it ends.
struct ForwardOpen {
    quirks: Arc<ServerQuirks>,
    connection: usize,
}

impl Drop for ForwardOpen {
    fn drop(&mut self) {
        if let Some(open) = self
            .quirks
            .forwards_open
            .lock()
            .unwrap()
            .get_mut(&self.connection)
        {
            *open -= 1;
        }
    }
}

/// The connections serving SFTP now, by connection number: the scripted
/// shell's `show sftp` counts them and `cut sftp` cuts them, so the smoke
/// test can see a Files tab's connection go and cut it.
type SftpServing = Arc<Mutex<HashMap<usize, russh::server::Handle>>>;

/// The remote forwards a server's clients asked for.
#[derive(Default)]
struct RemoteForwards {
    /// Asked for and not cancelled: address and port.
    active: Mutex<Vec<(String, u32)>>,
    /// How many were asked for, ever.
    asked: AtomicUsize,
    /// How many were cancelled, ever.
    cancelled: AtomicUsize,
}

/// What the shell's `remote` command prints: a forwarded-tcpip channel for
/// `address` port `port` opened, `text` sent, and two lines read back.
async fn remote_answer(
    handle: &russh::server::Handle,
    address: &str,
    port: u32,
    text: &str,
) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Ok(channel) = handle
        .channel_open_forwarded_tcpip(address, port, "198.51.100.7", 40123)
        .await
    else {
        return "remote: refused\r\n".into();
    };
    let mut stream = channel.into_stream();
    if stream
        .write_all(format!("{text}\n").as_bytes())
        .await
        .is_err()
    {
        return "remote: failed\r\n".into();
    }
    let mut back = Vec::new();
    let mut byte = [0u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(10), async {
        while back.iter().filter(|b| **b == b'\n').count() < 2 {
            match stream.read(&mut byte).await {
                Ok(1) => back.push(byte[0]),
                _ => break,
            }
        }
    })
    .await;
    if read.is_err() {
        return "remote: no answer\r\n".into();
    }
    let lines = String::from_utf8_lossy(&back);
    let lines: Vec<&str> = lines.lines().collect();
    format!("remote: {}\r\n", lines.join(" "))
}

impl Server for ScriptedServer {
    type Handler = ScriptedShell;

    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> ScriptedShell {
        self.alive.fetch_add(1, Ordering::SeqCst);
        ScriptedShell {
            authorized_keys: self.authorized_keys.clone(),
            forwarded: self.forwarded.clone(),
            channels: HashMap::new(),
            interactive: Interactive::Start,
            key_accepted: false,
            agent_forwarded: false,
            device: self.device.clone(),
            open: self.open.clone(),
            counted: false,
            logins: self.logins.clone(),
            one_channel: self.one_channel.clone(),
            session_channels: 0,
            unclaimed: HashMap::new(),
            sftp: self.sftp.clone(),
            sftp_quirks: self.sftp_quirks.clone(),
            sftp_serving: self.sftp_serving.clone(),
            scp: self.scp.clone(),
            scp_running: self.scp_running.clone(),
            execs: self.execs.clone(),
            connection: {
                static NEXT: AtomicUsize = AtomicUsize::new(0);
                NEXT.fetch_add(1, Ordering::SeqCst)
            },
            shells: self.shells.clone(),
            agent_requests: self.agent_requests.clone(),
            remote_forwards: self.remote_forwards.clone(),
            alive: self.alive.clone(),
            quirks: self.quirks.clone(),
            three_asked: 0,
        }
    }
}

impl Device {
    fn new(hostname: &str, privileged: bool) -> Self {
        Self {
            hostname: hostname.into(),
            privileged,
            config: Arc::default(),
            shown: Arc::default(),
            banner: Arc::default(),
            enable: Arc::default(),
            config_pace: Arc::default(),
            login_question: Arc::default(),
            typed_at_login: Arc::default(),
            echo_secret: Arc::default(),
            config_stall: Arc::default(),
            shell_start: Arc::default(),
            answers: Arc::default(),
        }
    }

    /// `show running-config`, counting it.
    fn running_config(&self) -> String {
        let n = self.shown.fetch_add(1, Ordering::SeqCst) + 1;
        device_config(&self.hostname, &self.config.lock().unwrap(), n)
    }

    fn prompt(&self, privileged: bool) -> Vec<u8> {
        let prompt = if privileged {
            device_prompt(&self.hostname)
        } else {
            unprivileged_prompt(&self.hostname)
        };
        match self.banner.lock().unwrap().as_deref() {
            None => prompt,
            Some(banner) => [format!("\r\n{banner}\r\n").into_bytes(), prompt].concat(),
        }
    }
}

struct ScriptedShell {
    /// The public keys [`USERNAME`] may log in with.
    authorized_keys: Arc<Vec<PublicKey>>,
    /// How many connections this server has forwarded (`direct-tcpip`).
    forwarded: Arc<AtomicUsize>,
    /// Pty size and pending input line, per channel.
    channels: HashMap<ChannelId, ShellState>,
    /// Where [`OTP_USERNAME`]'s login has got to.
    interactive: Interactive,
    /// [`KEY_THEN_PASSWORD_USERNAME`]'s key was accepted (the first step).
    key_accepted: bool,
    /// The client asked for its SSH agent to be forwarded.
    agent_forwarded: bool,
    /// How the shell starts, in device mode.
    device: Option<Device>,
    /// The server's count of open connections.
    open: Arc<OpenConnections>,
    /// Whether this connection is in `open`.
    counted: bool,
    /// The server's count of accepted logins.
    logins: Arc<AtomicUsize>,
    /// Whether the server refuses a connection's second session channel.
    one_channel: Arc<AtomicBool>,
    /// How many session channels this connection has opened.
    session_channels: usize,
    /// Session channels that have asked for neither a pty nor a shell yet:
    /// one may still become an SFTP session. A shell's is dropped (it is
    /// answered through the session, and a channel nobody reads would
    /// block the connection).
    unclaimed: HashMap<ChannelId, Channel<Msg>>,
    sftp: Arc<Mutex<sftp::SftpMode>>,
    sftp_quirks: Arc<sftp::SftpQuirks>,
    sftp_serving: SftpServing,
    /// This connection's number in `sftp_serving`.
    connection: usize,
    scp: Arc<Mutex<scp::ScpMode>>,
    scp_running: scp::Running,
    execs: scp::Execs,
    shells: Arc<AtomicUsize>,
    agent_requests: Arc<AtomicUsize>,
    remote_forwards: Arc<RemoteForwards>,
    alive: Arc<AtomicUsize>,
    quirks: Arc<ServerQuirks>,
    /// How many of [`THREE_QUESTIONS`] this login has asked.
    three_asked: usize,
}

impl Drop for ScriptedShell {
    fn drop(&mut self) {
        if self.counted {
            self.open.closed();
        }
        self.sftp_serving.lock().unwrap().remove(&self.connection);
        self.alive.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The user certificate authority every test server trusts for
/// [`CERT_USERNAME`]: one per test process.
pub fn user_ca() -> &'static PrivateKey {
    static CA: std::sync::OnceLock<PrivateKey> = std::sync::OnceLock::new();
    CA.get_or_init(|| PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap())
}

/// A user certificate of `key` for `principal`, signed by `ca`, valid
/// from a minute ago for an hour.
pub fn user_certificate(
    key: &PublicKey,
    principal: &str,
    ca: &PrivateKey,
) -> russh::keys::Certificate {
    let now = unix_now();
    certificate(
        key,
        russh::keys::ssh_key::certificate::CertType::User,
        &[principal],
        ca,
        now - 60..now + 3600,
    )
}

/// The authority that signs the test servers' host certificates.
#[allow(dead_code)]
pub fn host_ca() -> &'static PrivateKey {
    static CA: std::sync::OnceLock<PrivateKey> = std::sync::OnceLock::new();
    CA.get_or_init(|| PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap())
}

/// A certificate of `key` of type `cert_type` for `principals`, signed by
/// `ca`, valid for the Unix seconds `valid`.
#[allow(dead_code)]
pub fn certificate(
    key: &PublicKey,
    cert_type: russh::keys::ssh_key::certificate::CertType,
    principals: &[&str],
    ca: &PrivateKey,
    valid: std::ops::Range<u64>,
) -> russh::keys::Certificate {
    certificate_with_options(key, cert_type, principals, ca, valid, &[])
}

/// [`certificate`] carrying the critical `options` (name, value).
pub fn certificate_with_options(
    key: &PublicKey,
    cert_type: russh::keys::ssh_key::certificate::CertType,
    principals: &[&str],
    ca: &PrivateKey,
    valid: std::ops::Range<u64>,
    options: &[(&str, &str)],
) -> russh::keys::Certificate {
    use russh::keys::ssh_key::certificate::Builder;
    let mut builder = Builder::new_with_random_nonce(
        &mut rand::rng(),
        key.key_data().clone(),
        valid.start,
        valid.end,
    )
    .unwrap();
    builder.cert_type(cert_type).unwrap();
    builder.key_id("enodix test").unwrap();
    // The builder takes no empty list: a certificate for no principal is
    // the one it calls valid for all, which is how it reads on the wire.
    if principals.is_empty() {
        builder.all_principals_valid().unwrap();
    }
    for principal in principals {
        builder.valid_principal(*principal).unwrap();
    }
    for (name, value) in options {
        builder.critical_option(*name, *value).unwrap();
    }
    builder.sign(ca).unwrap()
}

/// Seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Writes `certificate` where OpenSSH looks for the certificate of the key
/// file `key_file`: beside it, as `<key file>-cert.pub`.
pub fn write_certificate_beside(
    key_file: &std::path::Path,
    certificate: &russh::keys::Certificate,
) {
    let mut name = key_file.as_os_str().to_owned();
    name.push("-cert.pub");
    std::fs::write(
        std::path::PathBuf::from(name),
        certificate.to_openssh().unwrap(),
    )
    .unwrap();
}

/// The login of [`OTP_USERNAME`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interactive {
    Start,
    /// The password method accepted the password.
    PasswordAccepted,
    AskedPassword,
    AskedCode,
    /// [`EXPIRED_USERNAME`]'s old password was given.
    AskedNewPassword,
}

fn ask(name: &'static str, instructions: &'static str, question: &'static str, echo: bool) -> Auth {
    Auth::Partial {
        name: name.into(),
        instructions: instructions.into(),
        prompts: vec![(question.into(), echo)].into(),
    }
}

fn ask_code() -> Auth {
    ask(CODE_NAME, CODE_INSTRUCTIONS, CODE_QUESTION, true)
}

struct ShellState {
    /// The terminal type of the pty request.
    term: String,
    cols: u32,
    rows: u32,
    line: Vec<u8>,
    /// Set while a flood is running; setting the flag stops it.
    flood: Option<Arc<AtomicBool>>,
    /// Set by `keys` (#109): each chunk received is shown in hex, one line
    /// per chunk, until a lone `q`.
    keys: bool,
    /// In device mode: at the privileged prompt.
    privileged: bool,
    /// In device mode: lines per page of `lines` output (0: no paging).
    page_length: u32,
    /// In device mode: what typed input goes to instead of a line.
    waiting: Waiting,
    /// The last byte typed was CR (so a LF right after it ends no line).
    after_cr: bool,
    /// In device mode: the name its prompt shows instead of the device's
    /// hostname (`prompt <name>`: a prompt that changes, as in config mode).
    prompt_name: Option<String>,
    /// In device mode: the whole prompt, as written (`prompt-as <text>`: a
    /// shell's or another device's prompt).
    prompt_as: Option<String>,
    /// While a file transfer program runs (#135, #136): where typed input
    /// goes, and whether through a cooked PTY.
    transfer: Option<(transfer_programs::Relayed, bool)>,
}

impl Default for ShellState {
    fn default() -> Self {
        Self {
            term: String::new(),
            cols: 0,
            rows: 0,
            line: Vec::new(),
            flood: None,
            keys: false,
            privileged: true,
            page_length: PAGE_LENGTH,
            waiting: Waiting::Line,
            after_cr: false,
            prompt_name: None,
            prompt_as: None,
            transfer: None,
        }
    }
}

/// What a device-mode shell does with typed input.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Waiting {
    /// A command line (as in every mode).
    Line,
    /// The enable secret (not echoed), the `tries`th time it is asked.
    Secret { typed: Vec<u8>, tries: u32 },
    /// The answer to [`LOGIN_QUESTION`] (not echoed).
    Login { typed: Vec<u8> },
    /// The answer to `ask`'s question (echoed).
    Confirm { typed: Vec<u8> },
    /// A line of `multiline`'s text at [`CONTINUE`] (echoed); `.` ends it.
    Continue { typed: Vec<u8> },
    /// A key at [`MORE`]: `lines` output goes on with line `next`, up to
    /// line `last`.
    More { next: u32, last: u32 },
    /// Nothing: `hang` (Ctrl+C ends it) or `pause`.
    Nothing,
}

/// Sends [`FLOOD_LINE`] until `stop` is set, then the interrupt and a prompt.
fn start_flood(channel: ChannelId, session: &Session, prompt: Vec<u8>) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let handle = session.handle();
    let flooding = stop.clone();
    tokio::spawn(async move {
        let chunk = FLOOD_LINE.repeat(200);
        while !flooding.load(Ordering::Relaxed) {
            if handle.data(channel, chunk.clone()).await.is_err() {
                return;
            }
        }
        let _ = handle.data(channel, [INTERRUPTED, &prompt].concat()).await;
    });
    stop
}

impl ScriptedShell {
    /// [`THREE_QUESTIONS_USERNAME`]'s login: the next question, the
    /// acceptance after the right third answer, or a refusal.
    fn three_questions(&mut self, response: Option<Response<'_>>) -> Auth {
        let answer = response
            .and_then(|mut answers| answers.next())
            .map(|answer| String::from_utf8_lossy(&answer).into_owned());
        let asked = self.three_asked;
        match (asked, answer) {
            (0, None) => {}
            (n @ 1..=3, Some(answer)) if answer == THREE_ANSWERS[n - 1] => {
                if n == 3 {
                    self.three_asked = 0;
                    return Auth::Accept;
                }
            }
            _ => {
                self.three_asked = 0;
                return Auth::reject();
            }
        }
        let question = THREE_QUESTIONS[asked];
        self.three_asked += 1;
        Auth::Partial {
            name: String::new().into(),
            instructions: String::new().into(),
            prompts: vec![(question.into(), asked == 0)].into(),
        }
    }

    /// What the shell prints on `channel` when it waits for a line.
    fn prompt(&self, channel: ChannelId) -> Vec<u8> {
        let state = self.channels.get(&channel);
        let privileged = state.is_none_or(|s| s.privileged);
        if let Some(prompt) = state.and_then(|s| s.prompt_as.as_deref()) {
            return format!("{prompt} ").into_bytes();
        }
        match (state.and_then(|s| s.prompt_name.as_deref()), &self.device) {
            (Some(name), Some(_)) if privileged => device_prompt(name),
            (Some(name), Some(_)) => unprivileged_prompt(name),
            _ => prompt_for(&self.device, privileged),
        }
    }

    fn run_line(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), russh::Error> {
        let device = self.device.is_some();
        let state = self.channels.entry(channel).or_default();
        let line = String::from_utf8_lossy(&std::mem::take(&mut state.line)).into_owned();
        let answer = self.device.as_ref().and_then(|device| {
            let answers = device.answers.lock().unwrap();
            let found = answers.iter().rev().find(|(of, _)| line.starts_with(of));
            found.map(|(_, text)| text.clone())
        });
        if let Some(text) = answer {
            session.data(channel, text.into_bytes())?;
            return session.data(channel, self.prompt(channel));
        }
        let mut words = line.split_whitespace();
        match words.next() {
            Some("size") => {
                let size = format!("{}x{}\r\n", state.cols, state.rows);
                session.data(channel, size.into_bytes())?;
            }
            Some("term") if !device => {
                session.data(channel, format!("{}\r\n", state.term).into_bytes())?;
            }
            // What the forwarded agent holds, if the client forwards one:
            // `agent keys: N` (or `agent: not forwarded`), after the prompt.
            Some("agent") => {
                // `agent unasked` reaches for the agent whether or not the
                // client forwards one, as a hostile server would.
                if self.agent_forwarded || words.next() == Some("unasked") {
                    let handle = session.handle();
                    tokio::spawn(async move {
                        let answer = match handle.channel_open_agent().await {
                            Ok(opened) => {
                                let mut agent = russh::keys::agent::client::AgentClient::connect(
                                    opened.into_stream(),
                                );
                                match agent.request_identities().await {
                                    Ok(keys) => format!("{AGENT_KEYS}{}\r\n", keys.len()),
                                    Err(_) => "agent: failed\r\n".into(),
                                }
                            }
                            Err(_) => "agent: refused\r\n".into(),
                        };
                        let _ = handle.data(channel, answer.into_bytes()).await;
                    });
                } else {
                    session.data(channel, &b"agent: not forwarded\r\n"[..])?;
                }
            }
            // A connection to the remote forward on PORT, as the device
            // takes one (#126): `remote PORT TEXT` opens a forwarded-tcpip
            // channel for it, sends TEXT and a newline, and prints the
            // first two lines that come back (an echo service's banner and
            // the echo) as `remote: <banner> <echo>`, or `remote: refused`;
            // `remote: not forwarded` if the client asked for none there.
            // `remote unasked PORT` opens one anyway, as a hostile device
            // would. `remote silent` leaves the next request for a remote
            // forward unanswered, and all that its connection sends after
            // it (#528).
            Some("remote") if line.split_whitespace().nth(1) == Some("silent") => {
                self.quirks
                    .hold_next_remote_forward
                    .store(true, Ordering::SeqCst);
                session.data(channel, &b"remote: silent\r\n"[..])?;
            }
            Some("remote") => {
                let mut next = words.next();
                let unasked = next == Some("unasked");
                if unasked {
                    next = words.next();
                }
                let port: u32 = next.and_then(|p| p.parse().ok()).unwrap_or(0);
                let text = words.collect::<Vec<_>>().join(" ");
                let address = self
                    .remote_forwards
                    .active
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(_, p)| *p == port)
                    .map(|(a, _)| a.clone())
                    .or_else(|| unasked.then(|| "localhost".to_owned()));
                match address {
                    Some(address) => {
                        let handle = session.handle();
                        tokio::spawn(async move {
                            let answer = remote_answer(&handle, &address, port, &text).await;
                            let _ = handle.data(channel, answer.into_bytes()).await;
                        });
                    }
                    None => session.data(channel, &b"remote: not forwarded\r\n"[..])?,
                }
            }
            // What the keys send: each chunk typed, in hex, as `key <hex>`;
            // `q` ends it (the smoke test, #109). Like a menu program, it
            // turns application keypad mode on (`ESC =`), and off at the end.
            Some("keys") => {
                state.keys = true;
                session.data(channel, &[0x1b, b'='][..])?;
                return Ok(());
            }
            Some("colors") => session.data(channel, COLOR_OUTPUT)?,
            Some("fullscreen") => session.data(channel, FULLSCREEN_OUTPUT)?,
            // A full-screen program that stays (#84): the alternate screen,
            // bracketed paste and application cursor keys; `program off`
            // leaves it.
            Some("program") => {
                let output: &[u8] = if words.next() == Some("off") {
                    PROGRAM_OFF
                } else {
                    PROGRAM_ON
                };
                session.data(channel, output)?;
            }
            // A cursor-position and a device-attributes request, which a
            // terminal answers by itself (the answers arrive as input).
            Some("query") => session.data(channel, &b"\x1b[6n\x1b[c"[..])?,
            // Mouse reporting (normal tracking, SGR encoding) on or off.
            Some("mouse") => {
                let mode = if words.next() == Some("off") {
                    b'l'
                } else {
                    b'h'
                };
                session.data(
                    channel,
                    [b"\x1b[?1000".as_slice(), &[mode], b"\x1b[?1006", &[mode]].concat(),
                )?;
            }
            Some("lines") => {
                let count: u32 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                if device && state.page_length > 0 && count > state.page_length {
                    let page = state.page_length;
                    state.waiting = Waiting::More {
                        next: page + 1,
                        last: count,
                    };
                    session.data(channel, numbered_range(1, page))?;
                    session.data(channel, MORE.as_bytes().to_vec())?;
                    return Ok(());
                }
                session.data(channel, numbered_lines(count))?;
            }
            // Like `lines`, but the pager line arrives in two reads, `<ms>`
            // apart.
            Some("splitmore") if device && state.page_length > 0 => {
                let count: u32 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let page = state.page_length;
                state.waiting = Waiting::More {
                    next: page + 1,
                    last: count.max(page + 1),
                };
                session.data(channel, numbered_range(1, page))?;
                session.data(channel, b" --Mo".to_vec())?;
                drip_lines(
                    channel,
                    session,
                    vec![b"re-- ".to_vec()],
                    Duration::from_millis(millis),
                );
                return Ok(());
            }
            Some("flood") => {
                let prompt = self.prompt(channel);
                let state = self.channels.entry(channel).or_default();
                state.flood = Some(start_flood(channel, session, prompt));
                return Ok(());
            }
            Some("exit") => {
                let status = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                session.exit_status_request(channel, status)?;
                session.eof(channel)?;
                session.close(channel)?;
                return Ok(());
            }
            Some("later") => {
                let seconds: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(1);
                let text = format!("{}\r\n", words.collect::<Vec<_>>().join(" "));
                let handle = session.handle();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(seconds)).await;
                    let _ = handle.data(channel, text.into_bytes()).await;
                });
            }
            // `lines <n>`, `<s>` seconds later (the smoke test's flood into a
            // tab that is not shown, #102).
            Some("later-lines") => {
                let seconds: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(1);
                let count: u32 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let handle = session.handle();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(seconds)).await;
                    let _ = handle.data(channel, numbered_lines(count)).await;
                });
            }
            // The terminal's bell, at once or after the seconds given.
            Some("bell") => {
                let seconds: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let handle = session.handle();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(seconds)).await;
                    let _ = handle.data(channel, b"\x07ding\r\n".to_vec()).await;
                });
            }
            Some("drop") => return Err(russh::Error::Disconnect),
            // File transfers (#135, #136): the programs of
            // `support::transfer_programs`, each a device the channel is
            // relayed to until it ends. `cooked <program>`: behind a PTY
            // left as a login shell has it, which takes CR for LF and
            // writes LF as CR LF.
            Some(name)
                if transfer_programs::Program::parse(line.trim_start_matches("cooked "))
                    .is_some() =>
            {
                let cooked = name == "cooked";
                let program = transfer_programs::Program::parse(line.trim_start_matches("cooked "))
                    .expect("checked above");
                let cuts = program.cuts;
                let prompt = self.prompt(channel);
                let relayed = program.run(self.quirks.transfers.clone())?;
                let (mut from_device, done) = relayed.reader()?;
                let state = self.channels.entry(channel).or_default();
                state.transfer = Some((relayed, cooked));
                // What the device says goes to the channel; once it is done,
                // the prompt (or the connection goes).
                let handle = session.handle();
                tokio::spawn(async move {
                    use tokio::io::AsyncReadExt;
                    let mut buffer = vec![0u8; 8192];
                    while let Ok(count) = from_device.read(&mut buffer).await {
                        let mut said = buffer[..count].to_vec();
                        if cooked {
                            said = said
                                .iter()
                                .flat_map(|&byte| match byte {
                                    b'\n' => vec![b'\r', b'\n'],
                                    byte => vec![byte],
                                })
                                .collect();
                        }
                        if count == 0 || handle.data(channel, said).await.is_err() {
                            break;
                        }
                    }
                    done.store(true, Ordering::SeqCst);
                    if cuts {
                        let _ = handle
                            .disconnect(
                                russh::Disconnect::ByApplication,
                                String::new(),
                                String::new(),
                            )
                            .await;
                        return;
                    }
                    let _ = handle
                        .data(channel, [&[13u8, 10][..], &prompt].concat())
                        .await;
                });
                return Ok(());
            }
            // Each argument a data message of its own: a character split
            // across reads, bytes that are not UTF-8.
            Some("raw") => {
                for word in words {
                    session.data(channel, decode_hex(word))?;
                }
            }
            // A console that answers a byte at a time.
            Some("slowly") => {
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(10);
                let text = words.collect::<Vec<_>>().join(" ").into_bytes();
                let prompt = self.prompt(channel);
                let handle = session.handle();
                tokio::spawn(async move {
                    for byte in text {
                        tokio::time::sleep(Duration::from_millis(millis)).await;
                        if handle.data(channel, vec![byte]).await.is_err() {
                            return;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(millis)).await;
                    let _ = handle
                        .data(channel, [b"\r\n".as_slice(), &prompt].concat())
                        .await;
                });
                return Ok(());
            }
            // Output and the end of the shell in one breath: the device
            // closes with data still in flight.
            Some("burst") => {
                let count: u32 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                session.data(channel, numbered_lines(count))?;
                session.exit_status_request(channel, 0)?;
                session.eof(channel)?;
                session.close(channel)?;
                if words.next() == Some("bye") {
                    let handle = session.handle();
                    tokio::spawn(async move {
                        let by = russh::Disconnect::ByApplication;
                        let _ = handle.disconnect(by, String::new(), String::new()).await;
                    });
                }
                return Ok(());
            }
            // Holds SFTP transfers from a byte offset on (the smoke test's
            // transfer that stays running), and lets them go again.
            Some("hold") if line.split_whitespace().nth(1) == Some("sftp") => {
                let offset: u64 = line
                    .split_whitespace()
                    .nth(2)
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                self.sftp_quirks.hold_from(offset);
                session.data(channel, format!("sftp held from {offset}\r\n").into_bytes())?;
            }
            Some("release") if line.split_whitespace().nth(1) == Some("sftp") => {
                self.sftp_quirks.release();
                session.data(channel, b"sftp released\r\n".to_vec())?;
            }
            // SCP refused as IOS does before `ip scp server enable`, or
            // served again.
            Some("scp") if matches!(line.split_whitespace().nth(1), Some("off" | "on")) => {
                let off = line.split_whitespace().nth(1) == Some("off");
                let mut mode = self.scp.lock().unwrap();
                mode.quirks
                    .retain(|quirk| *quirk != scp::ScpQuirk::AdministrativelyDisabled);
                if off {
                    mode.quirks.push(scp::ScpQuirk::AdministrativelyDisabled);
                }
                drop(mode);
                let text: &[u8] = if off { b"scp off\r\n" } else { b"scp on\r\n" };
                session.data(channel, text.to_vec())?;
            }
            // The connections serving SFTP (the Files tab's): how many, or
            // cut them as a device going down would.
            Some("show") if line.split_whitespace().nth(1) == Some("sftp") => {
                let count = self.sftp_serving.lock().unwrap().len();
                session.data(
                    channel,
                    format!(
                        "sftp connections: {count}

"
                    )
                    .into_bytes(),
                )?;
            }
            Some("cut") if words.next() == Some("sftp") => {
                let handles: Vec<_> = self
                    .sftp_serving
                    .lock()
                    .unwrap()
                    .drain()
                    .map(|(_, h)| h)
                    .collect();
                session.data(
                    channel,
                    format!(
                        "cut {} sftp connections

",
                        handles.len()
                    )
                    .into_bytes(),
                )?;
                for handle in handles {
                    tokio::spawn(async move {
                        let _ = handle
                            .disconnect(
                                russh::Disconnect::ByApplication,
                                "going down".into(),
                                "en".into(),
                            )
                            .await;
                    });
                }
            }
            Some("show") if words.next() == Some("hostname") && device => {
                if let Some(device) = &self.device {
                    session.data(channel, format!("{}\r\n", device.hostname).into_bytes())?;
                }
            }
            Some("show")
                if device
                    && !state.privileged
                    && line.split_whitespace().nth(1) == Some("running-config") =>
            {
                session.data(
                    channel,
                    format!("                ^\r\n{INVALID_INPUT}\r\n\r\n").into_bytes(),
                )?;
            }
            Some("show") if device && line.split_whitespace().nth(1) == Some("running-config") => {
                if let Some(device) = &self.device {
                    let config = device.running_config().replace('\n', "\r\n");
                    let stall = device.config_stall.lock().unwrap().clone();
                    let stalled = stall.and_then(|(line, pause)| {
                        let at = config.find(&format!("\n{line}\r\n"))? + 1 + line.len();
                        Some((at, pause))
                    });
                    if let Some((at, pause)) = stalled {
                        // Up to the end of that line, then its break and
                        // the rest after the pause.
                        let rest = [&config.as_bytes()[at..], &self.prompt(channel)].concat();
                        session.data(channel, config.as_bytes()[..at].to_vec())?;
                        drip_lines(channel, session, vec![rest], pause);
                        return Ok(());
                    }
                    let pace = *device.config_pace.lock().unwrap();
                    if let Some(pace) = pace {
                        // A line at a time, then the prompt.
                        let mut lines: Vec<Vec<u8>> = config
                            .split_inclusive('\n')
                            .map(|line| line.as_bytes().to_vec())
                            .collect();
                        lines.push(self.prompt(channel));
                        drip_lines(channel, session, lines, pace);
                        return Ok(());
                    }
                    session.data(channel, config.into_bytes())?;
                }
            }
            Some("configure") if device => {
                let text = line
                    .trim_start()
                    .strip_prefix("configure")
                    .unwrap_or("")
                    .trim();
                if let Some(device) = &self.device {
                    device.config.lock().unwrap().push(text.to_string());
                }
            }
            Some("echo") if device => {
                let text = line.trim_start().strip_prefix("echo").unwrap_or("").trim();
                session.data(channel, format!("{text}\r\n").into_bytes())?;
            }
            Some("terminal") if device && words.next() == Some("length") => {
                match words.next().and_then(|n| n.parse().ok()) {
                    Some(length) => state.page_length = length,
                    None => session.data(channel, unknown(&line))?,
                }
            }
            Some("enable")
                if device
                    && !state.privileged
                    && self
                        .device
                        .as_ref()
                        .is_some_and(|d| *d.enable.lock().unwrap() != EnableMode::Secret) =>
            {
                let mode = self
                    .device
                    .as_ref()
                    .map(|d| d.enable.lock().unwrap().clone())
                    .unwrap_or_default();
                match mode {
                    EnableMode::NotSet => {
                        session.data(channel, format!("{NO_ENABLE_PASSWORD}\r\n").into_bytes())?
                    }
                    EnableMode::Notice(text) => {
                        session.data(channel, format!("{text}\r\n").into_bytes())?;
                        state.privileged = true;
                    }
                    EnableMode::Secret => unreachable!("asks for the secret"),
                }
            }
            Some("enable") if device && !state.privileged => {
                state.waiting = Waiting::Secret {
                    typed: Vec::new(),
                    tries: 1,
                };
                session.data(channel, ENABLE_QUESTION.as_bytes().to_vec())?;
                return Ok(());
            }
            Some("enable") if device => {}
            // A question as IOS asks it (`Proceed with reload? [confirm]`),
            // answered by a line (echoed).
            Some("ask") if device => {
                let text = line.trim_start().strip_prefix("ask").unwrap_or("").trim();
                state.waiting = Waiting::Confirm { typed: Vec::new() };
                session.data(channel, format!("{text} {CONFIRM}").into_bytes())?;
                return Ok(());
            }
            // Takes lines at [`CONTINUE`] until one that is `.`.
            Some("multiline") if device => {
                state.waiting = Waiting::Continue { typed: Vec::new() };
                session.data(channel, CONTINUE.to_vec())?;
                return Ok(());
            }
            Some("disable") if device => state.privileged = false,
            Some("hang") if device => {
                state.waiting = Waiting::Nothing;
                return Ok(());
            }
            // Redraws the prompt and the line as typed (as a line editor
            // does), without a line break, and stays quiet for `<ms>`.
            Some("retype") if device => {
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let prompt = self.prompt(channel);
                let redraw = [prompt.clone(), line.trim().as_bytes().to_vec()].concat();
                let rest = [b"\r\n".to_vec(), prompt].concat();
                session.data(channel, redraw)?;
                drip_lines(channel, session, vec![rest], Duration::from_millis(millis));
                return Ok(());
            }
            // A progress line rewritten in place (carriage returns, no line
            // break), `<ms>` apart: `progress 10%` to `progress 100%`, then
            // `done` and the prompt.
            Some("progress") if device => {
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let mut lines: Vec<Vec<u8>> = (1..=9)
                    .map(|n| format!("progress {}%\r", n * 10).into_bytes())
                    .collect();
                lines.push(b"progress 100%\r\ndone\r\n".to_vec());
                lines.push(self.prompt(channel));
                drip_lines(channel, session, lines, Duration::from_millis(millis));
                return Ok(());
            }
            Some("drip") if device => {
                let count: u32 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let mut lines: Vec<Vec<u8>> = (1..=count)
                    .map(|n| format!("line {n}\r\n").into_bytes())
                    .collect();
                lines.push(self.prompt(channel));
                drip_lines(channel, session, lines, Duration::from_millis(millis));
                return Ok(());
            }
            // The prompt changes to show `name` (no name: the hostname
            // again), as a device entering or leaving config mode.
            // (`rename` does the same, as a command a job does not know to
            // change the prompt.)
            Some("prompt" | "rename") if device => {
                state.prompt_name = words.next().map(str::to_string);
            }
            // The prompt is the text as written from now on (no text: the
            // device's own again).
            Some("prompt-as") if device => {
                state.prompt_as = words.next().map(str::to_string);
            }
            // Shows `text` (the rest of the line), says nothing for `ms`,
            // then the line's end, [`HALT_REST`] and the prompt: a table
            // line that ends like a prompt, and a device that pauses there.
            Some("halt") if device => {
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let text = words.collect::<Vec<_>>().join(" ");
                let prompt = self.prompt(channel);
                let rest = [format!("\r\n{HALT_REST}\r\n").as_bytes(), &prompt].concat();
                session.data(channel, text.into_bytes())?;
                drip_lines(channel, session, vec![rest], Duration::from_millis(millis));
                return Ok(());
            }
            // The prompt, then after `ms` a log message on a line of its
            // own and the prompt again (as a device logging to the
            // terminal).
            Some("log") if device => {
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let text = words.collect::<Vec<_>>().join(" ");
                let prompt = self.prompt(channel);
                let message = [format!("\r\n{text}\r\n").as_bytes(), &prompt].concat();
                drip_lines(
                    channel,
                    session,
                    vec![message],
                    Duration::from_millis(millis),
                );
            }
            // A console that answers a byte at a time, `ms` apart, prompt
            // included.
            Some("crawl") if device => {
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(10);
                let text = words.collect::<Vec<_>>().join(" ");
                let prompt = self.prompt(channel);
                let bytes = [text.as_bytes(), b"\r\n", &prompt].concat();
                let lines = bytes.into_iter().map(|byte| vec![byte]).collect();
                drip_lines(channel, session, lines, Duration::from_millis(millis));
                return Ok(());
            }
            // Shows `before`, says nothing for `ms`, then shows `after`, the
            // line's end and the prompt: a device that answers after
            // seconds, half way through a line.
            Some("stall") if device => {
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let before = words.next().unwrap_or("").as_bytes().to_vec();
                let after = words.collect::<Vec<_>>().join(" ");
                let prompt = self.prompt(channel);
                let rest = [after.as_bytes(), b"\r\n", &prompt].concat();
                session.data(channel, before)?;
                drip_lines(channel, session, vec![rest], Duration::from_millis(millis));
                return Ok(());
            }
            Some("pause") if device => {
                let millis: u64 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                state.waiting = Waiting::Nothing;
                let prompt = self.prompt(channel);
                let handle = session.handle();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(millis)).await;
                    let _ = handle.data(channel, prompt).await;
                });
                return Ok(());
            }
            Some(_) if device => session.data(channel, unknown(&line))?,
            _ => {}
        }
        session.data(channel, self.prompt(channel))?;
        Ok(())
    }

    /// Takes a byte typed while a device-mode shell waits for something
    /// other than a line.
    fn take_waiting(
        &mut self,
        channel: ChannelId,
        byte: u8,
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        let Some(state) = self.channels.get_mut(&channel) else {
            return Ok(());
        };
        match &mut state.waiting {
            Waiting::Line | Waiting::Nothing => {}
            Waiting::Secret { typed, tries } if byte == b'\r' => {
                session.data(channel, &b"\r\n"[..])?;
                if typed == ENABLE_SECRET.as_bytes() {
                    state.privileged = true;
                } else if typed == DENIED_SECRET.as_bytes() {
                    session.data(channel, format!("{ACCESS_DENIED}\r\n").into_bytes())?;
                } else if *tries < 3 {
                    *tries += 1;
                    typed.clear();
                    session.data(channel, ENABLE_QUESTION.as_bytes().to_vec())?;
                    return Ok(());
                } else {
                    session.data(channel, format!("{BAD_SECRETS}\r\n").into_bytes())?;
                }
                state.waiting = Waiting::Line;
                session.data(channel, prompt_for(&self.device, state.privileged))?;
            }
            Waiting::Secret { typed, .. } => {
                typed.push(byte);
                if self
                    .device
                    .as_ref()
                    .is_some_and(|d| d.echo_secret.load(Ordering::SeqCst))
                {
                    session.data(channel, vec![byte])?;
                }
            }
            Waiting::Login { typed } if byte == b'\r' => {
                let answer = String::from_utf8_lossy(typed).into_owned();
                typed.clear();
                if let Some(device) = &self.device {
                    device.typed_at_login.lock().unwrap().push(answer.clone());
                }
                session.data(channel, &b"\r\n"[..])?;
                if answer == PASSWORD {
                    state.waiting = Waiting::Line;
                    session.data(channel, prompt_for(&self.device, state.privileged))?;
                } else {
                    session.data(channel, LOGIN_QUESTION.as_bytes().to_vec())?;
                }
            }
            Waiting::Login { typed } => typed.push(byte),
            Waiting::Confirm { typed } if byte == b'\r' => {
                let answer = String::from_utf8_lossy(typed).into_owned();
                session.data(channel, format!("\r\n{CONFIRMED}{answer}\r\n").into_bytes())?;
                state.waiting = Waiting::Line;
                session.data(channel, prompt_for(&self.device, state.privileged))?;
            }
            Waiting::Confirm { typed } => {
                typed.push(byte);
                session.data(channel, vec![byte])?;
            }
            Waiting::Continue { typed } if byte == b'\r' => {
                session.data(channel, b"\r\n".to_vec())?;
                if typed.as_slice() == b"." {
                    state.waiting = Waiting::Line;
                    session.data(channel, prompt_for(&self.device, state.privileged))?;
                } else {
                    typed.clear();
                    session.data(channel, CONTINUE.to_vec())?;
                }
            }
            Waiting::Continue { typed } => {
                typed.push(byte);
                session.data(channel, vec![byte])?;
            }
            Waiting::More { next, last } => {
                let (next, last) = (*next, *last);
                if self.quirks.ios_erase.load(Ordering::SeqCst) {
                    let back = vec![8u8; MORE.len()];
                    let erase = [back.clone(), vec![b' '; MORE.len()], back].concat();
                    session.data(channel, erase)?;
                } else {
                    session.data(channel, ERASE_MORE)?;
                }
                let end = next.saturating_add(state.page_length.max(1) - 1);
                if byte == b'q' || end >= last {
                    if byte != b'q' {
                        session.data(channel, numbered_range(next, last))?;
                    }
                    state.waiting = Waiting::Line;
                    session.data(channel, prompt_for(&self.device, state.privileged))?;
                } else {
                    session.data(channel, numbered_range(next, end))?;
                    session.data(channel, MORE.as_bytes().to_vec())?;
                    state.waiting = Waiting::More {
                        next: end + 1,
                        last,
                    };
                }
            }
        }
        Ok(())
    }
}

/// Sends `lines` on `channel` one at a time, `pace` apart (the first after
/// `pace`).
fn drip_lines(channel: ChannelId, session: &Session, lines: Vec<Vec<u8>>, pace: Duration) {
    let handle = session.handle();
    tokio::spawn(async move {
        for line in lines {
            tokio::time::sleep(pace).await;
            if handle.data(channel, line).await.is_err() {
                return;
            }
        }
    });
}

/// What the shell prints when it waits for a line: [`PROMPT`], or a
/// device's (privileged or not).
fn prompt_for(device: &Option<Device>, privileged: bool) -> Vec<u8> {
    match device {
        None => PROMPT.to_vec(),
        Some(device) => device.prompt(privileged),
    }
}

/// The bytes a word of hex digits stands for (`c3a9`); bad digits are
/// dropped.
fn decode_hex(word: &str) -> Vec<u8> {
    word.as_bytes()
        .chunks(2)
        .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

/// `bytes` as the words of hex digits the scripted shell's `raw` takes.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a device-mode shell prints for a line it does not know.
fn unknown(line: &str) -> Vec<u8> {
    format!("{UNKNOWN_COMMAND}{}\r\n", line.trim()).into_bytes()
}

impl Handler for ScriptedShell {
    type Error = russh::Error;

    async fn auth_succeeded(&mut self, _session: &mut Session) -> Result<(), Self::Error> {
        self.logins.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn lookup_dh_gex_group(
        &mut self,
        asked: &GexParams,
    ) -> Result<Option<DhGroup>, Self::Error> {
        let sizes = GroupSizes {
            min: asked.min_group_size(),
            preferred: asked.preferred_group_size(),
            max: asked.max_group_size(),
        };
        *self.quirks.asked_group_sizes.lock().unwrap() = Some(sizes);
        if let Some(group) = self.quirks.group.lock().unwrap().clone() {
            return Ok(Some(group));
        }
        // russh's own choice: the first built-in group above the preferred
        // size, else the first in range, else the 2048-bit one.
        let builtin = [&DH_GROUP14, &DH_GROUP16];
        let above = builtin
            .iter()
            .find(|group| group.bit_size() > sizes.preferred);
        let in_range = builtin
            .iter()
            .find(|group| (sizes.min..=sizes.max).contains(&group.bit_size()));
        Ok(Some((*above.or(in_range).unwrap_or(&&DH_GROUP14)).clone()))
    }

    async fn authentication_banner(&mut self) -> Result<Option<String>, Self::Error> {
        Ok(self.quirks.auth_banner.lock().unwrap().clone())
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.quirks.passwords_sent.fetch_add(1, Ordering::SeqCst);
        self.quirks.at(Stage::Login).await?;
        self.quirks.password_attempts.fetch_add(1, Ordering::SeqCst);
        if user == STALLING_USERNAME {
            return std::future::pending().await;
        }
        if self.quirks.refuse_password_method.load(Ordering::SeqCst) {
            return Ok(Auth::reject());
        }
        if user == USERNAME && password == PASSWORD {
            Ok(Auth::Accept)
        } else if user == KEY_THEN_PASSWORD_USERNAME && password == PASSWORD {
            // Only after the key: a password alone is not enough.
            if std::mem::take(&mut self.key_accepted) {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
        } else if user == OTP_USERNAME && password == PASSWORD {
            self.interactive = Interactive::PasswordAccepted;
            Ok(Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(&[MethodKind::KeyboardInteractive][..])),
                partial_success: true,
            })
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        self.quirks.at(Stage::Login).await?;
        if response.is_none() {
            self.quirks
                .interactive_attempts
                .fetch_add(1, Ordering::SeqCst);
        }
        if user == THREE_QUESTIONS_USERNAME {
            return Ok(self.three_questions(response));
        }
        if user == ASKED_USERNAME {
            let Some(answers) = response else {
                let (question, echo) = self
                    .quirks
                    .first_question
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or((PASSWORD_QUESTION.into(), false));
                let (name, instructions) = self
                    .quirks
                    .first_title
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_default();
                let times = self.quirks.first_times.load(Ordering::SeqCst).max(1);
                return Ok(Auth::Partial {
                    name: name.into(),
                    instructions: instructions.into(),
                    prompts: vec![(question.into(), echo); times].into(),
                });
            };
            let answers: Vec<String> = answers
                .map(|answer| String::from_utf8_lossy(&answer).into_owned())
                .collect();
            let right = answers == [PASSWORD];
            self.quirks
                .interactive_answers
                .lock()
                .unwrap()
                .extend(answers);
            return Ok(if right { Auth::Accept } else { Auth::reject() });
        }
        if ![OTP_USERNAME, INTERACTIVE_ONLY_USERNAME, EXPIRED_USERNAME].contains(&user) {
            return Ok(Auth::reject());
        }
        let answer = response
            .and_then(|mut answers| answers.next())
            .map(|answer| String::from_utf8_lossy(&answer).into_owned());
        let expired = user == EXPIRED_USERNAME;
        let ask_code = || match self.quirks.code_question.lock().unwrap().clone() {
            Some(question) => Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: vec![(question.into(), false)].into(),
            },
            None => ask_code(),
        };
        let (next, auth) = match (self.interactive, answer.as_deref()) {
            (Interactive::Start, None) => (
                Interactive::AskedPassword,
                ask("", "", PASSWORD_QUESTION, false),
            ),
            (Interactive::AskedPassword, Some(PASSWORD)) if expired => (
                Interactive::AskedNewPassword,
                ask(
                    EXPIRED_NAME,
                    EXPIRED_INSTRUCTIONS,
                    NEW_PASSWORD_QUESTION,
                    false,
                ),
            ),
            (Interactive::AskedNewPassword, Some(NEW_PASSWORD)) => {
                (Interactive::Start, Auth::Accept)
            }
            (Interactive::PasswordAccepted, None) => (Interactive::AskedCode, ask_code()),
            (Interactive::AskedPassword, Some(PASSWORD)) => (Interactive::AskedCode, ask_code()),
            (Interactive::AskedCode, Some(ONE_TIME_CODE)) => (Interactive::Start, Auth::Accept),
            _ => (Interactive::Start, Auth::reject()),
        };
        self.interactive = next;
        Ok(auth)
    }

    /// A key the server does not know is refused before the client signs
    /// with it, as OpenSSH does: for security keys (#124), where that
    /// decides whether the user has to touch one. Others are refused once
    /// they have signed.
    async fn auth_publickey_offered(
        &mut self,
        user: &str,
        offer: russh::server::PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        let key = offer.public_key.key_data();
        let unknown = (key.sk_ed25519().is_some() || key.sk_ecdsa_p256().is_some())
            && ![SECURITY_KEY_USERNAME, CERT_USERNAME].contains(&user)
            && !self.quirks.authorizes(offer.public_key);
        Ok(if unknown {
            Auth::reject()
        } else {
            Auth::Accept
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        self.quirks.at(Stage::Login).await?;
        self.quirks
            .keys_tried
            .lock()
            .unwrap()
            .push(key.public_key.fingerprint(Default::default()).to_string());
        self.quirks
            .signatures
            .lock()
            .unwrap()
            .push(key.algorithm.to_string());
        let known = self
            .authorized_keys
            .iter()
            .any(|authorized| authorized.key_data() == key.public_key.key_data())
            || self.quirks.authorizes(key.public_key);
        // russh has checked the signature before asking, so a security key
        // here has signed as one.
        let security_key = key.public_key.key_data().sk_ed25519().is_some_and(|sk| {
            self.authorized_keys
                .iter()
                .any(|authorized| authorized.key_data().ed25519() == Some(sk.public_key()))
        });
        if (user == USERNAME && known) || (user == SECURITY_KEY_USERNAME && security_key) {
            Ok(Auth::Accept)
        } else if user == KEY_THEN_PASSWORD_USERNAME && known {
            self.key_accepted = true;
            Ok(Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(&[MethodKind::Password][..])),
                partial_success: true,
            })
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_openssh_certificate(
        &mut self,
        user: &str,
        certificate: &russh::keys::Certificate,
    ) -> Result<Auth, Self::Error> {
        self.quirks.at(Stage::Login).await?;
        // russh has checked the signatures; trust is the server's to judge.
        self.quirks.keys_tried.lock().unwrap().push(
            certificate
                .public_key()
                .fingerprint(Default::default())
                .to_string(),
        );
        let ca = user_ca().public_key().fingerprint(Default::default());
        let trusted = certificate.validate([&ca]).is_ok()
            && certificate.valid_principals().iter().any(|p| p == user);
        if user == CERT_USERNAME && trusted {
            Ok(Auth::Accept)
        } else if user == KEY_THEN_PASSWORD_USERNAME && trusted {
            // A first step, as for a key: the password follows.
            self.key_accepted = true;
            Ok(Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(&[MethodKind::Password][..])),
                partial_success: true,
            })
        } else {
            Ok(Auth::reject())
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.quirks.at(Stage::ChannelOpen).await?;
        self.session_channels += 1;
        if self.session_channels > 1 && self.quirks.second_channel_unanswered.load(Ordering::SeqCst)
        {
            // Dropped, it would refuse.
            std::mem::forget(reply);
            return Ok(());
        }
        if self.session_channels > 1 && self.one_channel.load(Ordering::SeqCst) {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        let privileged = self.device.as_ref().is_none_or(|d| d.privileged);
        self.channels.insert(
            channel.id(),
            ShellState {
                privileged,
                ..ShellState::default()
            },
        );
        if !self.counted {
            self.counted = true;
            self.open.opened();
        }
        self.unclaimed.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    /// Forwards the channel to `host:port` over TCP, as a bastion does for
    /// a client that jumps through it.
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.quirks.refuse_forwarding.load(Ordering::SeqCst) {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        let Ok(port) = u16::try_from(port_to_connect) else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        // Connected on the side, as OpenSSH's sshd does: the connection
        // keeps answering meanwhile (keepalives, other channels), even
        // while the address never answers (#140).
        let host = host_to_connect.to_owned();
        let forwarded = self.forwarded.clone();
        let quirks = self.quirks.clone();
        let connection = self.connection;
        let full = {
            let most = *quirks.most_forwards.lock().unwrap();
            let mut open = quirks.forwards_open.lock().unwrap();
            let open = open.entry(connection).or_default();
            let full = most.is_some_and(|most| *open >= most);
            *open += usize::from(!full);
            full
        };
        if full {
            reply.reject(ChannelOpenFailure::ResourceShortage).await;
            return Ok(());
        }
        let counted = ForwardOpen {
            quirks: quirks.clone(),
            connection,
        };
        tokio::spawn(async move {
            let _counted = counted;
            match TcpStream::connect((host.as_str(), port)).await {
                Ok(mut socket) => {
                    let after = *quirks.confirm_forwards_after.lock().unwrap();
                    if let Some(after) = after {
                        tokio::time::sleep(after).await;
                    }
                    reply.accept().await;
                    forwarded.fetch_add(1, Ordering::Relaxed);
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut socket).await;
                }
                Err(_) => reply.reject(ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }

    /// A remote forward: granted, and kept (port 0 is given one of its
    /// own), so that the shell's `remote` command and the tests can open
    /// channels for it. Nothing listens for real.
    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let asked = self.remote_forwards.asked.fetch_add(1, Ordering::SeqCst);
        if self
            .quirks
            .hold_next_remote_forward
            .swap(false, Ordering::SeqCst)
        {
            std::future::pending::<()>().await;
        }
        while self.quirks.hold_remote_forwards.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if *port == 0 {
            *port = 41000 + u32::try_from(asked).unwrap_or(0);
        }
        self.remote_forwards
            .active
            .lock()
            .unwrap()
            .push((address.to_owned(), *port));
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        address: &str,
        port: u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let mut active = self.remote_forwards.active.lock().unwrap();
        let before = active.len();
        active.retain(|(a, p)| !(a == address && *p == port));
        self.remote_forwards
            .cancelled
            .fetch_add(1, Ordering::SeqCst);
        Ok(active.len() != before)
    }

    async fn agent_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        self.agent_forwarded = true;
        self.agent_requests.fetch_add(1, Ordering::SeqCst);
        session.channel_success(channel)?;
        Ok(true)
    }

    async fn x11_request(
        &mut self,
        channel: ChannelId,
        _single_connection: bool,
        x11_auth_protocol: &str,
        x11_auth_cookie: &str,
        x11_screen_number: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.quirks.x11_asked.lock().unwrap().push(X11Asked {
            protocol: x11_auth_protocol.into(),
            cookie: x11_auth_cookie.into(),
            screen: x11_screen_number,
        });
        let answer = *self.quirks.x11_answer.lock().unwrap();
        match answer {
            X11Answer::Yes => session.channel_success(channel)?,
            X11Answer::No => session.channel_failure(channel)?,
            X11Answer::Nothing => {}
        }
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.unclaimed.remove(&channel);
        let state = self.channels.entry(channel).or_default();
        state.term = term.to_string();
        state.cols = col_width;
        state.rows = row_height;
        session.channel_success(channel)
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let state = self.channels.entry(channel).or_default();
        state.cols = col_width;
        state.rows = row_height;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.quirks.at(Stage::ShellRequest).await?;
        self.unclaimed.remove(&channel);
        if self.session_channels > 1 && self.quirks.second_shell_unanswered.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.shells.fetch_add(1, Ordering::SeqCst);
        if self
            .quirks
            .print_before_shell_without_end
            .load(Ordering::SeqCst)
        {
            let handle = session.handle();
            tokio::spawn(async move {
                let chunk = b"no shell yet, but more output\r\n".repeat(1000);
                while handle.data(channel, chunk.clone()).await.is_ok() {}
            });
            return Ok(());
        }
        let early = self.quirks.shell_banner.lock().unwrap().clone();
        if let Some(early) = early {
            session.data(channel, early)?;
        }
        session.channel_success(channel)?;
        if self
            .device
            .as_ref()
            .is_some_and(|d| d.login_question.load(Ordering::SeqCst))
        {
            self.channels.entry(channel).or_default().waiting =
                Waiting::Login { typed: Vec::new() };
            return session.data(channel, LOGIN_QUESTION.as_bytes().to_vec());
        }
        let start = self
            .device
            .as_ref()
            .and_then(|d| d.shell_start.lock().unwrap().clone());
        if let Some(pieces) = start {
            let handle = session.handle();
            tokio::spawn(async move {
                for (pause, piece) in pieces {
                    tokio::time::sleep(pause).await;
                    if handle.data(channel, piece).await.is_err() {
                        return;
                    }
                }
            });
            return Ok(());
        }
        session.data(channel, self.prompt(channel))
    }

    /// SFTP as [`TestSshServer::serve_sftp`] and its siblings say; any
    /// other subsystem (NETCONF) is refused at once, so a client that asks
    /// for one fails instead of waiting for an answer.
    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.quirks.at(Stage::Subsystem).await?;
        let mode = self.sftp.lock().unwrap().clone();
        let claimed = self.unclaimed.remove(&channel);
        match (name, mode, claimed) {
            ("sftp", sftp::SftpMode::Serve(root), Some(claimed)) => {
                // Its data is the SFTP server's, not a shell's.
                self.channels.remove(&channel);
                session.channel_success(channel)?;
                self.sftp_serving
                    .lock()
                    .unwrap()
                    .insert(self.connection, session.handle());
                let server = sftp::FolderServer::new(root, self.sftp_quirks.clone());
                let stream = sftp::Mangling::new(claimed.into_stream(), self.sftp_quirks.clone());
                russh_sftp::server::run(stream, server).await;
            }
            ("sftp", sftp::SftpMode::Silent, _) => {
                self.channels.remove(&channel);
                session.channel_success(channel)?;
            }
            ("sftp", sftp::SftpMode::CloseAtOnce, _) => {
                self.channels.remove(&channel);
                session.channel_success(channel)?;
                session.exit_status_request(channel, 0)?;
                session.eof(channel)?;
                session.close(channel)?;
            }
            ("sftp", sftp::SftpMode::CloseAndHangUp, _) => {
                self.channels.remove(&channel);
                session.channel_success(channel)?;
                session.exit_status_request(channel, 0)?;
                session.eof(channel)?;
                session.close(channel)?;
                session.disconnect(russh::Disconnect::ByApplication, "", "en")?;
            }
            _ => session.channel_failure(channel)?,
        }
        Ok(())
    }

    /// `scp -t` / `scp -f` as [`TestSshServer::serve_scp`] and
    /// [`TestSshServer::scp_quirk`] say; any other command is refused.
    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.execs.lock().unwrap().push(data.to_vec());
        let mut mode = self.scp.lock().unwrap().clone();
        let offered = mode.root.is_some() || !mode.quirks.is_empty();
        let command = String::from_utf8_lossy(data).into_owned();
        mode.preserve = scp::preserves(&command);
        match (
            scp::parse(&command),
            offered,
            self.unclaimed.remove(&channel),
        ) {
            (Some((to_server, path)), true, Some(claimed)) => {
                // Its data is SCP's, not a shell's.
                self.channels.remove(&channel);
                session.channel_success(channel)?;
                tokio::spawn(scp::serve(
                    claimed,
                    to_server,
                    path,
                    mode,
                    session.handle(),
                    self.scp_running.clone(),
                ));
            }
            (None, _, Some(claimed)) if mode.answers.iter().any(|(line, _)| *line == command) => {
                self.channels.remove(&channel);
                session.channel_success(channel)?;
                let mut answers = mode.answers.into_iter();
                let (_, text) = answers
                    .find(|(line, _)| *line == command)
                    .expect("checked above");
                tokio::spawn(scp::print(claimed, text, session.handle()));
            }
            (None, _, Some(claimed))
                if mode
                    .checks
                    .as_ref()
                    .is_some_and(|c| checksum::accepts(c, &command)) =>
            {
                self.channels.remove(&channel);
                session.channel_success(channel)?;
                let checks = mode.checks.clone().expect("checked above");
                tokio::spawn(checksum::serve(claimed, command, checks));
            }
            _ => session.channel_failure(channel)?,
        }
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        // Data on a forwarded channel is the forwarding task's, not a
        // shell's (russh passes it to both).
        if !self.channels.contains_key(&channel) {
            return Ok(());
        }
        let delay = *self.quirks.input_delay.lock().unwrap();
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        if let Some(state) = self.channels.get_mut(&channel) {
            if let Some((program, cooked)) = &state.transfer {
                if program.ended() {
                    state.transfer = None;
                } else {
                    let typed = |byte: &u8| match byte {
                        b'\r' if *cooked => b'\n',
                        byte => *byte,
                    };
                    program.write(&data.iter().map(typed).collect::<Vec<u8>>());
                    return Ok(());
                }
            }
        }
        if let Some(state) = self.channels.get_mut(&channel).filter(|s| s.keys) {
            if data == b"q" {
                state.keys = false;
                let prompt = self.prompt(channel);
                session.data(channel, [&b"\x1b>q\r\n"[..], &prompt].concat())?;
            } else {
                let hex: String = data.iter().map(|byte| format!("{byte:02x}")).collect();
                session.data(channel, format!("key {hex}\r\n").into_bytes())?;
            }
            return Ok(());
        }
        for &byte in data {
            // Enter is CR, LF or CR LF, as a tty's line discipline takes
            // it (scripts such as Netmiko's send LF).
            let state = self.channels.entry(channel).or_default();
            let after_cr = std::mem::replace(&mut state.after_cr, byte == b'\r');
            let byte = match byte {
                b'\n' if after_cr => continue,
                b'\n' => b'\r',
                other => other,
            };
            if byte == CTRL_C {
                let state = self.channels.entry(channel).or_default();
                state.line.clear();
                state.waiting = Waiting::Line;
                match state.flood.take() {
                    // The flood prints the interrupt and prompt as it stops.
                    Some(stop) => stop.store(true, Ordering::Relaxed),
                    None => session.data(channel, [INTERRUPTED, &self.prompt(channel)].concat())?,
                }
            } else if self
                .channels
                .get(&channel)
                .is_some_and(|s| s.waiting != Waiting::Line)
            {
                self.take_waiting(channel, byte, session)?;
            } else if self
                .channels
                .get(&channel)
                .is_some_and(|s| s.flood.is_some())
            {
                // Input typed during a flood is not echoed, like a busy device.
            } else if byte == b'\r' && self.channels[&channel].line == b"freeze" {
                // The whole connection stops answering, keepalives
                // included, like a link that went silent.
                return std::future::pending().await;
            } else if byte == b'\r' {
                session.data(channel, &b"\r\n"[..])?;
                self.run_line(channel, session)?;
            } else {
                let style = *self.quirks.echo.lock().unwrap();
                let typed = self.channels.entry(channel).or_default().line.len();
                let blank = byte == b' ' || byte == b'\t';
                match style {
                    EchoStyle::Normal => session.data(channel, vec![byte])?,
                    EchoStyle::Off => {}
                    EchoStyle::Stars => session.data(channel, b"*".to_vec())?,
                    EchoStyle::WrapAt(width) => {
                        session.data(channel, vec![byte])?;
                        if width > 0 && (typed + 1).is_multiple_of(width) {
                            session.data(channel, &b"\r\n"[..])?;
                        }
                    }
                    EchoStyle::TrimBlanks => {
                        // Blanks wait for the byte after them.
                        if !blank {
                            let line = &self.channels[&channel].line;
                            let held = line
                                .iter()
                                .rev()
                                .take_while(|b| **b == b' ' || **b == b'\t')
                                .count();
                            let mut shown = line[line.len() - held..].to_vec();
                            shown.push(byte);
                            session.data(channel, shown)?;
                        }
                    }
                    EchoStyle::PauseAfter(count, pause) => {
                        if typed == count {
                            tokio::time::sleep(pause).await;
                        }
                        session.data(channel, vec![byte])?;
                    }
                }
                self.channels.entry(channel).or_default().line.push(byte);
            }
        }
        Ok(())
    }
}

/// What the scripted shell prints for `lines <count>` (unpaged).
pub fn numbered_lines(count: u32) -> Vec<u8> {
    numbered_range(1, count)
}

/// `line <first>` to `line <last>`, one per row.
pub fn numbered_range(first: u32, last: u32) -> Vec<u8> {
    (first..=last)
        .flat_map(|n| format!("line {n}\r\n").into_bytes())
        .collect()
}

/// Waits for the next state change, discarding output on the way.
pub async fn next_state(events: &mut SessionEvents) -> SessionState {
    tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::State(state)) => return state,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                Some(SessionEvent::Prompt(prompt)) => {
                    panic!("expected a state change, got the login prompt {prompt:?}")
                }
                Some(SessionEvent::HostKey(question)) => {
                    panic!("expected a state change, got the host-key question {question:?}")
                }
                Some(SessionEvent::AgentForwarding(question)) => {
                    panic!(
                        "expected a state change, got the agent forwarding question {question:?}"
                    )
                }
                Some(SessionEvent::RemoteForward(question)) => {
                    panic!("expected a state change, got the remote forward question {question:?}")
                }
                // Announced just before `Connected`; tests about it read it
                // with `next_algorithms`.
                Some(SessionEvent::Algorithms(_)) => {}
                // Reported as they change; `port_forwards.rs` reads them
                // from the manager.
                Some(SessionEvent::Forwards(_)) => {}
                // Transfer progress: `serial_transfer.rs` reads it.
                Some(SessionEvent::Transfer(_)) => {}
                // ZMODEM offers: `zmodem_transfer.rs` reads them.
                Some(SessionEvent::ZmodemOffer(_) | SessionEvent::ZmodemOfferClosed) => {}
                // Login answers: `login_answers.rs` reads them.
                Some(SessionEvent::LoginAnswered(_)) => {}
                // What a connecting session waits for (#413):
                // `system_ssh_query.rs` reads it.
                Some(SessionEvent::Waiting(_)) => {}
                // The connections it shares: `shared_jumps.rs` reads them.
                Some(SessionEvent::SharedJumps(_)) => {}
                // X11 forwarding on or off: `x11_forwarding.rs` reads it.
                Some(SessionEvent::X11(_)) => {}
                Some(SessionEvent::X11Forwarding(question)) => {
                    panic!("expected a state change, got the X11 question {question:?}")
                }
                Some(SessionEvent::LogFailed(failure)) => {
                    panic!("expected a state change, got the log failure {failure:?}")
                }
                Some(SessionEvent::Backup(outcome)) => {
                    panic!("expected a state change, got the backup outcome {outcome:?}")
                }
                None => panic!("session events ended while waiting for a state change"),
            }
        }
    })
    .await
    .expect("timed out waiting for a state change")
}

/// Waits for the algorithms the session negotiated (announced just before
/// `Connected`), discarding output on the way.
pub async fn next_algorithms(events: &mut SessionEvents) -> Vec<NegotiatedAlgorithms> {
    tokio::time::timeout(WAIT, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Algorithms(algorithms)) => return algorithms,
                Some(SessionEvent::Output(bytes)) => events.acknowledge(bytes.len()),
                other => panic!("expected the negotiated algorithms, got {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for the negotiated algorithms")
}

/// Waits for the server's next login questions.
pub async fn next_prompt(events: &mut SessionEvents) -> LoginPrompt {
    let event = tokio::time::timeout(WAIT, events.next())
        .await
        .expect("timed out waiting for a login prompt");
    match event {
        Some(SessionEvent::Prompt(prompt)) => prompt,
        other => panic!("expected a login prompt, got {other:?}"),
    }
}

/// Waits for the question whether to trust the server's host key.
pub async fn next_host_key_question(events: &mut SessionEvents) -> HostKeyQuestion {
    let event = tokio::time::timeout(WAIT, events.next())
        .await
        .expect("timed out waiting for a host-key question");
    match event {
        Some(SessionEvent::HostKey(question)) => question,
        other => panic!("expected a host-key question, got {other:?}"),
    }
}

/// Checks that nothing comes for half a second: the session took no
/// answer and goes on waiting for the one to the question it asked (#98).
pub async fn still_waiting(events: &mut SessionEvents) {
    if let Ok(event) = tokio::time::timeout(Duration::from_millis(500), events.next()).await {
        panic!("expected the session to wait for the answer, got {event:?}");
    }
}

/// Collects output until it ends with `expected`, and returns all of it.
///
/// Panics if a state change arrives first or nothing matching arrives in time.
pub async fn output_ending_with(events: &mut SessionEvents, expected: &[u8]) -> Vec<u8> {
    output_batches_ending_with(events, expected).await.concat()
}

/// Like [`output_ending_with`], but returns each output event separately.
pub async fn output_batches_ending_with(
    events: &mut SessionEvents,
    expected: &[u8],
) -> Vec<Vec<u8>> {
    let mut batches = Vec::new();
    let mut received = Vec::new();
    let result = tokio::time::timeout(WAIT, async {
        while !received.ends_with(expected) {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    received.extend_from_slice(&bytes);
                    batches.push(bytes);
                }
                // A forward's count of connections changes as the device
                // opens and ends them, between any two outputs (#349).
                Some(SessionEvent::Forwards(_)) => {}
                other => panic!("expected output, got {other:?}"),
            }
        }
    })
    .await;
    if result.is_err() {
        panic!(
            "timed out waiting for output ending with {:?}; received {:?}",
            String::from_utf8_lossy(expected),
            String::from_utf8_lossy(&received)
        );
    }
    batches
}

/// Collects (and acknowledges) output until at least `bytes` bytes have
/// come, and returns them.
pub async fn output_of_at_least(events: &mut SessionEvents, bytes: usize) -> Vec<u8> {
    let mut received = Vec::new();
    tokio::time::timeout(WAIT, async {
        while received.len() < bytes {
            match events.next().await {
                Some(SessionEvent::Output(batch)) => {
                    events.acknowledge(batch.len());
                    received.extend_from_slice(&batch);
                }
                other => panic!("expected output, got {other:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("only {} of {bytes} bytes came", received.len()));
    received
}

/// Collects (and acknowledges) the output until the session closes, within
/// `bound`: what arrived, and why it closed. Panics on anything else, or if
/// the session is still open after `bound`.
pub async fn output_until_closed(
    events: &mut SessionEvents,
    bound: Duration,
) -> (Vec<u8>, enodix_core::session::CloseReason) {
    let mut received = Vec::new();
    let closed = tokio::time::timeout(bound, async {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => {
                    events.acknowledge(bytes.len());
                    received.extend_from_slice(&bytes);
                }
                Some(SessionEvent::State(SessionState::Closed(reason))) => return reason,
                Some(
                    SessionEvent::State(_) | SessionEvent::Algorithms(_) | SessionEvent::Waiting(_),
                ) => {}
                other => panic!("expected output or the end, got {other:?}"),
            }
        }
    })
    .await;
    match closed {
        Ok(reason) => (received, reason),
        Err(_) => panic!(
            "still open after {bound:?}; received {} bytes ending {:?}",
            received.len(),
            String::from_utf8_lossy(&received[received.len().saturating_sub(200)..])
        ),
    }
}

/// Collects output without acknowledging it until none arrives for `quiet`.
pub async fn unacknowledged_output(events: &mut SessionEvents, quiet: Duration) -> Vec<u8> {
    let mut received = Vec::new();
    loop {
        match tokio::time::timeout(quiet, events.next()).await {
            Ok(Some(SessionEvent::Output(bytes))) => received.extend_from_slice(&bytes),
            Ok(other) => panic!("expected output, got {other:?}"),
            Err(_) => return received,
        }
    }
}

/// What the device showed, in a session log: without the header and the
/// footer the logger writes (#150). A text without them is returned as it
/// is.
pub fn log_body(log: &str) -> String {
    let Some(rest) = log.strip_prefix("# Session log\n") else {
        return log.to_owned();
    };
    let text = rest.split_once("\n\n").map_or("", |(_, body)| body);
    match text.rfind("\n# Ended: ") {
        Some(at) => text[..at].to_owned(),
        None => text.to_owned(),
    }
}

/// Waits until `folder` holds a session log that was begun: its file is there,
/// with its header, and the record knows of it. A session does not wait for
/// that (#492), so its prompt can come first.
pub async fn log_begun(folder: &std::path::Path) {
    logs_begun(folder, 1).await;
}

/// [`log_begun`], for `count` logs in one folder.
pub async fn logs_begun(folder: &std::path::Path, count: usize) {
    let begun = || {
        let holds_text = |entry: &std::fs::DirEntry| {
            std::fs::metadata(entry.path()).is_ok_and(|file| file.len() > 0)
        };
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        entries.filter(holds_text).count() >= count
    };
    tokio::time::timeout(WAIT, async {
        while !begun() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{count} logs were not begun in {}", folder.display()));
}

/// A program in `folder` that does nothing for a minute, whatever it is
/// given: a client whose connection can end without its noticing.
#[cfg(unix)]
pub fn waiting_program(folder: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let script = folder.join("waiting");
    std::fs::write(&script, "#!/bin/sh\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// The same, as a batch file.
#[cfg(windows)]
pub fn waiting_program(folder: &std::path::Path) -> PathBuf {
    let script = folder.join("waiting.cmd");
    std::fs::write(&script, "@echo off\r\nping -n 61 127.0.0.1 >nul\r\n").unwrap();
    script
}
