//! Inherited connection settings.
//!
//! A folder's settings file and a host's own file may both set connection
//! settings ([`Settings`]). What applies to a host or folder
//! ([`EffectiveSettings`]) follows these rules, walking from the workspace
//! root down to it:
//!
//! - a single-value setting comes from the nearest definition: the host,
//!   then its folder, then each parent up to the root, else a default;
//! - web links merge by name, a nearer link replacing one of the same name;
//! - tags add up.
//!
//! Every effective value carries its [`Origin`], so the interface can show
//! where it came from. Later features give each setting its behaviour; the
//! port is already used when connecting.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use serde_norway::{Mapping, Value};

use super::{detail_text, normalize, optional_text, plain, EditError};
use crate::paste::{MAX_PASTE_LINE_DELAY_MS, MAX_PASTE_WAIT_PROMPT_SECS};
use crate::session::{Keepalive, PortForward, PortNameRule};

/// File keys of the settings.
pub(super) const PROTOCOL: &str = "protocol";
pub(super) const PORT: &str = "port";
pub(super) const CREDENTIAL_PROFILE: &str = "credential_profile";
pub(super) const JUMP_HOST: &str = "jump_host";
pub(super) const LEGACY_CRYPTO: &str = "legacy_crypto";
pub(super) const AGENT_FORWARDING: &str = "agent_forwarding";
pub(super) const X11_FORWARDING: &str = "x11_forwarding";
pub(super) const ANSWER_LOGIN: &str = "answer_login";
pub(super) const ENTER_ENABLE: &str = "enter_enable";
pub(super) const CONNECT_TIMEOUT: &str = "connect_timeout";
pub(super) const KEEPALIVE: &str = "keepalive";
pub(super) const KEEPALIVE_MAX: &str = "keepalive_max";
pub(super) const ANTI_IDLE: &str = "anti_idle";
pub(super) const ANTI_IDLE_SEND: &str = "anti_idle_send";
pub(super) const BREAK_SEQUENCE: &str = "break_sequence";
pub(super) const LOGGING: &str = "logging";
pub(super) const VERIFY_UPLOADS: &str = "verify_uploads";
pub(super) const AUTO_RECONNECT: &str = "auto_reconnect";
pub(super) const LOG_TIMESTAMPS: &str = "log_timestamps";
pub(super) const LOG_TIME_ZONE: &str = "log_time_zone";
pub(super) const LOG_HEADER: &str = "log_header";
pub(super) const LOG_ROTATE_DAILY: &str = "log_rotate_daily";
pub(super) const LOG_MAX_SIZE: &str = "log_max_size";
pub(super) const LOG_KEEP_DAYS: &str = "log_keep_days";
pub(super) const LOG_RAW: &str = "log_raw";
pub(super) const LOG_ACTIONS: &str = "log_actions";
pub(super) const BACKUP_ON_LOGIN: &str = "backup_on_login";
pub(super) const BACKUP_KEEP_VERSIONS: &str = "backup_keep_versions";
pub(super) const BACKUP_KEEP_DAYS: &str = "backup_keep_days";
pub(super) const ENVIRONMENT: &str = "environment";
pub(super) const PASTE_LINE_DELAY: &str = "paste_line_delay";
pub(super) const PASTE_WAIT_PROMPT: &str = "paste_wait_prompt";
pub(super) const TERMINAL_TYPE: &str = "terminal_type";
pub(super) const ENCODING: &str = "encoding";
pub(super) const BACKSPACE: &str = "backspace";
pub(super) const DELETE_KEY: &str = "delete_key";
pub(super) const ENTER_SENDS: &str = "enter_sends";
pub(super) const LOCAL_ECHO: &str = "local_echo";
pub(super) const TELNET_TLS: &str = "telnet_tls";
pub(super) const TLS_CA_FILE: &str = "tls_ca_file";
pub(super) const PROXY: &str = "proxy";
pub(super) const PROXY_LOGIN: &str = "proxy_login";
pub(super) const PROXY_COMMAND: &str = "proxy_command";
pub(super) const PLATFORM: &str = "platform";
pub(super) const SERIAL: &str = "serial";
pub(super) const WEB_LINKS: &str = "web_links";
pub(super) const FORWARDS: &str = "forwards";
pub(super) const BUTTONS: &str = "buttons";

/// Serial parameter keys, inside `serial`.
const SERIAL_PORT: &str = "port";
/// What a serial port's setting must be, after the setting's name.
const SERIAL_PORT_RULE: &str = "must be the name of a serial port, such as COM3 or /dev/ttyUSB0";
const BAUD_RATE: &str = "baud_rate";
const DATA_BITS: &str = "data_bits";
const PARITY: &str = "parity";
const STOP_BITS: &str = "stop_bits";
const FLOW_CONTROL: &str = "flow_control";

/// Every key read inside `serial`.
pub(super) const SERIAL_KEYS: [&str; 6] = [
    SERIAL_PORT,
    BAUD_RATE,
    DATA_BITS,
    PARITY,
    STOP_BITS,
    FLOW_CONTROL,
];

/// Serial parameters when nothing sets them: 9600 8N1, no flow control.
pub const DEFAULT_BAUD_RATE: u32 = 9600;
pub const DEFAULT_DATA_BITS: u8 = 8;
pub const DEFAULT_STOP_BITS: u8 = 1;

/// The connect timeout, in seconds, when nothing sets it (the session's
/// default), and the longest one allowed.
pub const DEFAULT_CONNECT_TIMEOUT_SECONDS: u32 =
    crate::session::DEFAULT_CONNECT_TIMEOUT.as_secs() as u32;
pub const MAX_CONNECT_TIMEOUT_SECONDS: u32 = 3600;

/// The longest interval, in seconds, a keepalive or anti-idle can be set to
/// (a day), and the most keepalives that can be left unanswered (#111).
pub const MAX_INTERVAL_SECONDS: u32 = 86_400;
pub const MAX_KEEPALIVE_MAX: u32 = 100;
/// The longest anti-idle string, in bytes.
pub const MAX_ANTI_IDLE_SEND_BYTES: usize = 256;
/// The longest break sequence, in bytes.
pub const MAX_BREAK_SEQUENCE_BYTES: usize = 32;

/// A time in seconds that may be turned off (`keepalive`, `anti_idle`):
/// written `30` or `off` in the file, a number or `"off"` over the IPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interval {
    Off,
    /// 1 to [`MAX_INTERVAL_SECONDS`].
    Seconds(u32),
}

/// The keepalive setting as a session is given it; unset, it sends one per
/// connect timeout.
pub(super) fn as_sent(keepalive: Option<&Effective<Interval>>) -> Keepalive {
    match keepalive.map(|keepalive| keepalive.value) {
        None => Keepalive::PerConnectTimeout,
        Some(Interval::Off) => Keepalive::Off,
        Some(Interval::Seconds(seconds)) => Keepalive::Every(Duration::from_secs(seconds.into())),
    }
}

impl Interval {
    fn is_valid(self) -> bool {
        match self {
            Self::Off => true,
            Self::Seconds(seconds) => (1..=MAX_INTERVAL_SECONDS).contains(&seconds),
        }
    }

    /// `None` for off.
    pub fn duration(self) -> Option<std::time::Duration> {
        match self {
            Self::Off => None,
            Self::Seconds(seconds) => Some(std::time::Duration::from_secs(seconds.into())),
        }
    }
}

impl Serialize for Interval {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Off => serializer.serialize_str("off"),
            Self::Seconds(seconds) => serializer.serialize_u32(*seconds),
        }
    }
}

impl<'de> Deserialize<'de> for Interval {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Seconds(u32),
            Text(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Seconds(seconds) => Ok(Self::Seconds(seconds)),
            Raw::Text(text) if text.trim().eq_ignore_ascii_case("off") => Ok(Self::Off),
            Raw::Text(_) => Err(serde::de::Error::custom("expected a number or \"off\"")),
        }
    }
}

/// The most versions, and the most days, a config history can be told to
/// keep (#163).
pub const MAX_BACKUP_KEEP_VERSIONS: u32 = 100_000;
pub const MAX_BACKUP_KEEP_DAYS: u32 = 36_500;

/// The most days session logs can be kept, and the largest size, in MiB,
/// a session log file can be given before a new one starts (#152).
pub const MAX_LOG_KEEP_DAYS: u32 = 36_500;
pub const MAX_LOG_MAX_SIZE_MIB: u32 = 10_240;

/// The settings one host file or folder settings file sets itself. `None`
/// (or an empty list) means it does not set it, so it inherits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The protocol a plain "connect" uses.
    pub protocol: Option<Protocol>,
    /// Without one anywhere, the protocol's own default port applies.
    pub port: Option<u16>,
    /// The name of a credential profile; never a secret.
    pub credential_profile: Option<String>,
    /// The id of another host of the workspace to connect through.
    pub jump_host: Option<String>,
    pub legacy_crypto: Option<bool>,
    /// Forward the SSH agent to the host (off unless set): see
    /// [`crate::session::SshTarget::agent_forwarding`].
    pub agent_forwarding: Option<bool>,
    /// Show the windows of the host's programs on this computer's X server
    /// (off unless set, #687): see
    /// [`crate::session::SshTarget::x11_forwarding`].
    pub x11_forwarding: Option<X11Forwarding>,
    /// Whether a telnet or serial session answers the device's own login
    /// questions from the credential profile (off unless set, #131): see
    /// `crate::session::LoginAnswers`.
    pub answer_login: Option<bool>,
    /// Whether a telnet or serial session whose login it answered goes on
    /// to enter privileged mode with the profile's enable secret (off
    /// unless set, #131).
    pub enter_enable: Option<bool>,
    /// How long, in seconds, opening a session may wait on the device (1
    /// to [`MAX_CONNECT_TIMEOUT_SECONDS`]).
    pub connect_timeout: Option<u32>,
    /// How often an SSH session sends a keepalive when the device is
    /// silent, in seconds, or `off` (#111). Unset: one per connect timeout.
    pub keepalive: Option<Interval>,
    /// How many keepalives may go unanswered before the session is lost (1
    /// to [`MAX_KEEPALIVE_MAX`]). Unset: as many as fit in 3 minutes
    /// ([`Keepalive::default_max`](crate::session::Keepalive::default_max)).
    pub keepalive_max: Option<u32>,
    /// How often the session sends the device something to keep it from
    /// logging the user out, in seconds, or `off` (#111).
    pub anti_idle: Option<Interval>,
    /// What anti-idle sends, as typed input: never to a session in the
    /// multi-send group. Unset: nothing the device shows (an SSH
    /// keepalive request that asks for no answer, a telnet NOP).
    pub anti_idle_send: Option<String>,
    /// What a console server takes for a break on the device's console line
    /// (`~b`, #136): typed by Send break in a session that has no break of
    /// its own (SSH, raw TCP), once the user approved it.
    pub break_sequence: Option<String>,
    pub logging: Option<bool>,
    /// Whether an upload to the host is checked on the device with its
    /// platform's checksum command (#166); on unless set. Written
    /// `verify_uploads: off` or `false` to turn it off.
    pub verify_uploads: Option<bool>,
    /// Whether a session that drops tries again by itself (see
    /// [`crate::session::CloseReason::allows_auto_reconnect`]).
    pub auto_reconnect: Option<bool>,
    /// Whether session logs write the time before each line.
    pub log_timestamps: Option<bool>,
    /// The zone of the times a session log writes before each line (#150).
    pub log_time_zone: Option<LogTimeZone>,
    /// Whether a session log starts with who, where and when, and ends
    /// with when and why (#150); on unless set.
    pub log_header: Option<bool>,
    /// Whether a session log starts a new file at midnight (#152); on
    /// unless set.
    pub log_rotate_daily: Option<bool>,
    /// The size, in MiB, at which a session log starts a new file (#152);
    /// 0 never does; 100 unless set.
    pub log_max_size: Option<u32>,
    /// How many days a session log's files are kept (#152); 0, or nothing,
    /// keeps them all.
    pub log_keep_days: Option<u32>,
    /// Whether a session also writes what the device sent, byte for byte,
    /// to a raw log beside the text log (#152); off unless set.
    pub log_raw: Option<bool>,
    /// Whether a session log gets a line for each snippet steps run and
    /// confirmed paste in the session (#153); on unless set.
    pub log_actions: Option<bool>,
    /// Whether every SSH session to the host saves its configuration in
    /// the config history once connected (see [`crate::job::LoginBackup`]).
    pub backup_on_login: Option<bool>,
    /// How many versions of the host's configuration the config history
    /// keeps (0, or nothing, keeps all; #163).
    pub backup_keep_versions: Option<u32>,
    /// How many days the config history keeps a version (0, or nothing,
    /// keeps all; #163).
    pub backup_keep_days: Option<u32>,
    pub environment: Option<Environment>,
    /// Milliseconds to wait between pasted lines (0 to
    /// [`MAX_PASTE_LINE_DELAY_MS`]), for slow devices.
    pub paste_line_delay: Option<u32>,
    /// Seconds a paste waits for the device's prompt after each line, at
    /// most, before it stops (1 to [`MAX_PASTE_WAIT_PROMPT_SECS`]); 0 (or
    /// nothing) does not wait for it, only for the line delay (#115).
    pub paste_wait_prompt: Option<u32>,
    /// The terminal type sessions to the host announce (`TERM`).
    pub terminal_type: Option<TerminalType>,
    /// The character encoding of what the device sends and takes.
    pub encoding: Option<Encoding>,
    /// What the Backspace key sends (#100).
    pub backspace: Option<BackspaceKey>,
    /// What the Delete key sends (#100).
    pub delete_key: Option<DeleteKey>,
    /// What Enter sends over telnet and raw TCP (#133); unset, `crlf` for
    /// telnet and `cr` for raw.
    pub enter_sends: Option<EnterSends>,
    /// Whether telnet and raw sessions echo typed input themselves (#133).
    pub local_echo: Option<LocalEcho>,
    /// Whether telnet runs over TLS (#133); off unless set. Its default
    /// port is then 992.
    pub telnet_tls: Option<bool>,
    /// A file of the certificate authorities a telnet session over TLS
    /// checks the device's certificate against, instead of the system's
    /// (#133): a path, relative to the workspace folder unless absolute.
    pub tls_ca_file: Option<String>,
    /// The SOCKS5 or HTTP proxy this computer reaches the host (or its
    /// first jump host) through, as written: `socks5://host:port`,
    /// `http://host:port`, or `off` to connect directly whatever a folder
    /// says (#127; checked by [`crate::session::ProxySetting::parse`]).
    pub proxy: Option<String>,
    /// The name of the secret holding the proxy's login
    /// (`username:password`); never the login itself (#127).
    pub proxy_login: Option<String>,
    /// A local program that carries the connection to the host (or its
    /// first jump host) on its standard input and output, as written
    /// (#127; checked by [`crate::session::ProxyCommandSpec::parse`]).
    /// Never set in the same file as `proxy`; the nearer of the two counts.
    pub proxy_command: Option<String>,
    /// The kind of device (`eos`, `srlinux`, ...), as written; any text.
    pub platform: Option<String>,
    /// Links set here, in file order; names are unique.
    pub web_links: Vec<WebLink>,
    /// Port forwards set here, in file order; names are unique (#21).
    pub forwards: Vec<ForwardSetting>,
    /// The names of the forwards set here that cannot be used, left out of
    /// `forwards` when the file was read and named among the workspace's
    /// problems (#126). Each still drops a forward of its name set further
    /// up, so that name stays off for everything below until it is fixed.
    /// Only ever read from a file: never written, never sent.
    #[serde(skip)]
    pub unusable_forwards: Vec<String>,
    /// Whether the `environment` set here cannot be read (its value, or
    /// the whole file): what is below then counts as production, unless
    /// something nearer sets its own, until the file is put right (#514).
    /// Only ever read from a file: never written, never sent.
    #[serde(skip)]
    pub unusable_environment: bool,
    /// Whether the `telnet_tls` set here cannot be read: it then counts as
    /// on, so that a login is never sent in clear for a slip in the file
    /// (#514). Only ever read from a file: never written, never sent.
    #[serde(skip)]
    pub unusable_telnet_tls: bool,
    /// Whether the `jump_host` set here cannot be read: what is below is
    /// then not connected to, unless something nearer sets its own, rather
    /// than reached around it (#620). Only ever read
    /// from a file: never written, never sent.
    #[serde(skip)]
    pub unusable_jump_host: bool,
    /// Whether the `proxy` or `proxy_command` set here cannot be read, or
    /// both are set: as `unusable_jump_host` (#620).
    #[serde(skip)]
    pub unusable_proxy: bool,
    /// The snippets pinned to the button bar here, by name, in order (#107).
    pub buttons: Vec<String>,
    pub serial: SerialSettings,
}

/// Serial line parameters set at one level; each one inherits on its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SerialSettings {
    /// The serial port to open, as the system names it (`COM3`,
    /// `/dev/ttyUSB0`); never blank.
    pub port: Option<String>,
    pub baud_rate: Option<u32>,
    /// 5 to 8.
    pub data_bits: Option<u8>,
    pub parity: Option<Parity>,
    /// 1 or 2.
    pub stop_bits: Option<u8>,
    pub flow_control: Option<FlowControl>,
}

/// A named link to a web page about the host, such as its GUI. The URL is a
/// template, filled as snippets are (see [`crate::template`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebLink {
    pub name: String,
    pub url: String,
}

impl WebLink {
    pub fn new(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            url: url.into(),
        }
    }

    /// The URL with its variables filled from `values` (a host's: see
    /// [`super::ResolvedHost::variables`]). Values are inserted as they are.
    pub fn fill(
        &self,
        values: &crate::template::Variables,
    ) -> Result<String, crate::template::MissingVariables> {
        crate::template::Template::parse(&self.url).fill(values)
    }
}

/// A named port forward, as written in a settings file (see
/// [`PortForward::parse`]): `L [address:]port:host:port`,
/// `D [address:]port` or `R [address:]port:[host:]port` (#126), or
/// [`FORWARD_OFF`] to drop a forward of that name set further up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardSetting {
    pub name: String,
    pub forward: String,
}

/// What a forward set to it means: none of that name here.
pub const FORWARD_OFF: &str = "off";

impl ForwardSetting {
    pub fn new(name: impl Into<String>, forward: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            forward: forward.into(),
        }
    }

    /// Whether it drops the forward of its name rather than setting one.
    pub fn is_off(&self) -> bool {
        self.forward.trim().eq_ignore_ascii_case(FORWARD_OFF)
    }

    /// The forward it sets; `None` when it is off. A local or dynamic
    /// forward from the workspace listens on a loopback address only
    /// (127.0.0.1, `localhost`, ::1 or none): a shared workspace must not
    /// open this computer's ports to the network (#21 review); any other
    /// address is refused. A remote one listens on the device, on whatever
    /// address it names: the user sees it before it is opened (#126).
    pub fn port_forward(&self) -> Option<Result<PortForward, String>> {
        (!self.is_off()).then(|| {
            let forward = PortForward::parse(&self.name, &self.forward)?;
            if !forward.is_remote() && !forward.bind.is_loopback() {
                return Err(format!(
                    "`{}` would listen on {}, reachable from the network; a forward \
                     in the workspace listens on 127.0.0.1 or ::1 only, so leave the \
                     address out",
                    self.forward.trim(),
                    match forward.bind {
                        std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED) => {
                            "every address (`*`)".to_owned()
                        }
                        address => address.to_string(),
                    }
                ));
            }
            Ok(forward)
        })
    }
}

/// Defines a setting's choice of values, named in files as they are here
/// (in lower case).
macro_rules! choice {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$doc])*
        // Serialized as written in files ("utf-8", "xterm-256color"), so
        // that the interface shows and sends the same text.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                Self::parse(&text).ok_or_else(|| {
                    serde::de::Error::custom(format!("`{text}` is not {}", Self::expected()))
                })
            }
        }

        impl $name {
            const ALL: &[(Self, &'static str)] = &[$((Self::$variant, $text)),+];

            /// The value as written in files.
            pub fn as_str(self) -> &'static str {
                Self::ALL
                    .iter()
                    .find(|(value, _)| *value == self)
                    .map_or("", |(_, text)| text)
            }

            fn parse(text: &str) -> Option<Self> {
                Self::ALL
                    .iter()
                    .find(|(_, known)| *known == text)
                    .map(|(value, _)| *value)
            }

            fn expected() -> String {
                let names: Vec<&str> = Self::ALL.iter().map(|(_, text)| *text).collect();
                format!("one of {}", names.join(", "))
            }
        }
    };
}

choice!(
    /// How to reach a host.
    Protocol {
        Ssh = "ssh",
        Telnet = "telnet",
        Raw = "raw",
        Serial = "serial",
    }
);

choice!(
    /// What kind of network a host belongs to.
    Environment {
        Production = "production",
        Staging = "staging",
        Lab = "lab",
    }
);

choice!(
    /// What the host's programs may do to this computer's X server (#687):
    /// nothing, what an untrusted program may, or all.
    X11Forwarding {
        Off = "off",
        Limited = "limited",
        Full = "full",
    }
);

choice!(
    /// The terminal type a session announces to the device (SSH's pty
    /// request, telnet's terminal type). Some equipment draws its menus
    /// wrongly with the default.
    TerminalType {
        Xterm256Color = "xterm-256color",
        Xterm = "xterm",
        Vt100 = "vt100",
        Ansi = "ansi",
        Linux = "linux",
    }
);

choice!(
    /// How the bytes a device sends and takes stand for characters. The
    /// terminal and the session log use UTF-8; the other encodings (single
    /// byte, for older equipment) are converted by the session.
    Encoding {
        Utf8 = "utf-8",
        Iso8859_1 = "iso-8859-1",
        Windows1252 = "windows-1252",
        Cp437 = "cp437",
    }
);

// The `choice!` macro defines the enum, so the default is written out.
#[allow(clippy::derivable_impls)]
impl Default for Encoding {
    fn default() -> Self {
        Self::Utf8
    }
}

// The `choice!` macro defines the enum, so the default is written out.
#[allow(clippy::derivable_impls)]
impl Default for TerminalType {
    fn default() -> Self {
        Self::Xterm256Color
    }
}

choice!(
    /// The zone of the times in a session log's lines (#150): the local
    /// time as it always was, the local time with its offset from UTC
    /// (`+02:00`), or UTC (`Z`).
    LogTimeZone {
        Local = "local",
        Offset = "offset",
        Utc = "utc",
    }
);

// The `choice!` macro defines the enum, so the default is written out.
#[allow(clippy::derivable_impls)]
impl Default for LogTimeZone {
    fn default() -> Self {
        Self::Local
    }
}

choice!(
    /// What the Backspace key sends (#100). Some devices, boot loaders and
    /// terminal servers want `^H`.
    BackspaceKey {
        Delete = "delete",
        ControlH = "control-h",
    }
);

choice!(
    /// What the Delete key sends (#100): the VT220 sequence `ESC [ 3 ~`, a
    /// DEL (`0x7F`) or a `^H`.
    DeleteKey {
        Vt220 = "vt220",
        Delete = "delete",
        ControlH = "control-h",
    }
);

// The `choice!` macro defines the enum, so the default is written out.
#[allow(clippy::derivable_impls)]
impl Default for BackspaceKey {
    fn default() -> Self {
        Self::Delete
    }
}

// The `choice!` macro defines the enum, so the default is written out.
#[allow(clippy::derivable_impls)]
impl Default for DeleteKey {
    fn default() -> Self {
        Self::Vt220
    }
}

choice!(
    /// What Enter sends over telnet and raw TCP (#133): CR LF, the telnet
    /// end of line and what the session always sent, or a bare CR (what
    /// most raw console ports want).
    EnterSends {
        Crlf = "crlf",
        Cr = "cr",
    }
);

// The `choice!` macro defines the enum, so the default is written out.
#[allow(clippy::derivable_impls)]
impl Default for EnterSends {
    fn default() -> Self {
        Self::Crlf
    }
}

choice!(
    /// Whether telnet and raw sessions echo typed input on the terminal
    /// themselves (#133): `auto` while the device has not offered to echo
    /// (telnet's rule; a raw port does not negotiate and its device
    /// echoes, so raw does not echo), `on` always, `off` never.
    LocalEcho {
        Auto = "auto",
        On = "on",
        Off = "off",
    }
);

// The `choice!` macro defines the enum, so the default is written out.
#[allow(clippy::derivable_impls)]
impl Default for LocalEcho {
    fn default() -> Self {
        Self::Auto
    }
}

choice!(Parity {
    None = "none",
    Odd = "odd",
    Even = "even",
    Mark = "mark",
    Space = "space",
});

choice!(FlowControl {
    None = "none",
    Hardware = "hardware",
    Software = "software",
});

/// Where an effective setting comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Origin {
    /// Nothing sets it; the built-in default applies.
    Default,
    /// The host's own file.
    Host,
    /// The settings file of the folder at `path` (`""` is the root).
    Folder { path: String },
}

/// A setting's value and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Effective<T> {
    pub value: T,
    pub origin: Origin,
}

/// What applies to a host or folder once inheritance is resolved. Settings
/// without a default are `None` when nothing sets them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EffectiveSettings {
    pub protocol: Effective<Protocol>,
    /// `None`: the protocol's own default port.
    pub port: Option<Effective<u16>>,
    pub credential_profile: Option<Effective<String>>,
    pub jump_host: Option<Effective<String>>,
    /// Where the `jump_host` that would apply is set, when it cannot be
    /// read (#620): `jump_host` is then `None`, and nothing connects
    /// ([`super::JumpChainError::Unreadable`]).
    pub unusable_jump_host: Option<Origin>,
    pub legacy_crypto: Effective<bool>,
    pub agent_forwarding: Effective<bool>,
    pub x11_forwarding: Effective<X11Forwarding>,
    /// Off by default (#131).
    pub answer_login: Effective<bool>,
    /// Off by default (#131).
    pub enter_enable: Effective<bool>,
    /// In seconds.
    pub connect_timeout: Effective<u32>,
    /// `None`: one per connect timeout.
    pub keepalive: Option<Effective<Interval>>,
    /// By default as many as fit in 3 minutes, 2 at least.
    pub keepalive_max: Effective<u32>,
    /// Off by default.
    pub anti_idle: Effective<Interval>,
    /// `None`: nothing the device shows.
    pub anti_idle_send: Option<Effective<String>>,
    /// `None`: an SSH or raw TCP session has no break.
    pub break_sequence: Option<Effective<String>>,
    pub logging: Effective<bool>,
    /// On by default.
    pub verify_uploads: Effective<bool>,
    /// Off by default.
    pub auto_reconnect: Effective<bool>,
    /// Off by default.
    pub log_timestamps: Effective<bool>,
    /// Local time without a zone by default.
    pub log_time_zone: Effective<LogTimeZone>,
    /// On by default.
    pub log_header: Effective<bool>,
    /// On by default.
    pub log_rotate_daily: Effective<bool>,
    /// In MiB; 100 by default, 0 for no limit.
    pub log_max_size: Effective<u32>,
    /// 0 (keep every file) by default.
    pub log_keep_days: Effective<u32>,
    /// Off by default.
    pub log_raw: Effective<bool>,
    pub log_actions: Effective<bool>,
    /// Off by default.
    pub backup_on_login: Effective<bool>,
    /// 0 (keep every version) by default.
    pub backup_keep_versions: Effective<u32>,
    /// 0 (keep every version) by default.
    pub backup_keep_days: Effective<u32>,
    pub environment: Option<Effective<Environment>>,
    /// In milliseconds; 0 (no delay) by default.
    pub paste_line_delay: Effective<u32>,
    /// In seconds; 0 (do not wait for the prompt) by default.
    pub paste_wait_prompt: Effective<u32>,
    /// `xterm-256color` by default.
    pub terminal_type: Effective<TerminalType>,
    /// UTF-8 by default.
    pub encoding: Effective<Encoding>,
    /// DEL (`0x7F`) by default.
    pub backspace: Effective<BackspaceKey>,
    /// The `ESC [ 3 ~` sequence by default.
    pub delete_key: Effective<DeleteKey>,
    /// CR LF by default.
    pub enter_sends: Effective<EnterSends>,
    /// `auto` by default.
    pub local_echo: Effective<LocalEcho>,
    /// Off by default.
    pub telnet_tls: Effective<bool>,
    /// `None`: the system's certificate authorities.
    pub tls_ca_file: Option<Effective<String>>,
    /// `None`: connected directly (as `off`).
    pub proxy: Option<Effective<String>>,
    /// `None`: the proxy is sent no login.
    pub proxy_login: Option<Effective<String>>,
    /// `None`: no proxy command; also when a nearer `proxy` is set (and
    /// then `proxy` is `None` when a nearer `proxy_command` is).
    pub proxy_command: Option<Effective<String>>,
    /// Where the `proxy` or `proxy_command` that would apply is set, when
    /// it cannot be read (#620): both are then `None`, and nothing
    /// connects unless a jump host is reached first.
    pub unusable_proxy: Option<Origin>,
    pub platform: Option<Effective<String>>,
    /// Merged by name: the order a name first appears, from the root down.
    pub web_links: Vec<Effective<WebLink>>,
    /// Merged by name as web links are; a nearer `off` drops one.
    pub forwards: Vec<Effective<ForwardSetting>>,
    /// The pins that apply, the nearest level's first (host, then its
    /// folder, then each parent), each name once ignoring case (#107).
    pub buttons: Vec<Effective<String>>,
    pub serial: EffectiveSerial,
    /// Every tag from the root down, once each, from its nearest origin.
    pub tags: Vec<Effective<String>>,
}

/// Effective serial line parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EffectiveSerial {
    /// `None` when nothing sets one: a session has to be told which.
    pub port: Option<Effective<String>>,
    pub baud_rate: Effective<u32>,
    pub data_bits: Effective<u8>,
    pub parity: Effective<Parity>,
    pub stop_bits: Effective<u8>,
    pub flow_control: Effective<FlowControl>,
}

/// One step of the walk from the root: who sets what there.
pub(super) struct Level<'a> {
    pub origin: Origin,
    pub settings: &'a Settings,
    pub tags: &'a [String],
}

/// Resolves the levels, ordered from the workspace root to the host or
/// folder itself.
pub(super) fn resolve(levels: &[Level<'_>]) -> EffectiveSettings {
    fn nearest<T>(
        levels: &[Level<'_>],
        get: impl Fn(&Settings) -> Option<T>,
    ) -> Option<Effective<T>> {
        levels.iter().rev().find_map(|level| {
            get(level.settings).map(|value| Effective {
                value,
                origin: level.origin.clone(),
            })
        })
    }
    /// The value found, or where the one is that cannot be read.
    fn readable<T>(found: Option<Effective<Option<T>>>) -> (Option<Effective<T>>, Option<Origin>) {
        match found {
            None => (None, None),
            Some(Effective {
                value: None,
                origin,
            }) => (None, Some(origin)),
            Some(Effective {
                value: Some(value),
                origin,
            }) => (Some(Effective { value, origin }), None),
        }
    }
    fn or_default<T>(found: Option<Effective<T>>, value: T) -> Effective<T> {
        found.unwrap_or(Effective {
            value,
            origin: Origin::Default,
        })
    }

    // The nearest that is set counts, readable or not (#620): one that
    // cannot be read is never replaced by one further up, nor by none.
    let (jump_host, unusable_jump_host) = readable(nearest(levels, |s| {
        if s.unusable_jump_host {
            Some(None)
        } else {
            s.jump_host.clone().map(Some)
        }
    }));
    // The nearer of `proxy` and `proxy_command` counts too (#127).
    let (proxy, unusable_proxy) = readable(nearest(levels, |s| {
        if s.unusable_proxy {
            Some(None)
        } else if let Some(command) = &s.proxy_command {
            Some(Some((None, Some(command.clone()))))
        } else {
            s.proxy.clone().map(|proxy| Some((Some(proxy), None)))
        }
    }));
    let (proxy, proxy_command) = match proxy {
        None => (None, None),
        Some(Effective {
            value: (proxy, command),
            origin,
        }) => {
            let at = |value: String| Effective {
                value,
                origin: origin.clone(),
            };
            (proxy.map(at), command.map(at))
        }
    };

    let mut web_links: Vec<Effective<WebLink>> = Vec::new();
    let mut tags: Vec<Effective<String>> = Vec::new();
    // `None` where a nearer level replaced or dropped one.
    let mut forwards: Vec<Option<Effective<ForwardSetting>>> = Vec::new();
    let mut buttons: Vec<Effective<String>> = Vec::new();
    // Where each link, tag and forward is in its list, and the buttons there are:
    // looking through the lists instead takes quadratic time, and one file
    // with 100,000 tags held up the window (#502).
    let mut link_at: HashMap<&str, usize> = HashMap::new();
    let mut tag_at: HashMap<&str, usize> = HashMap::new();
    let mut forward_at: HashMap<&str, usize> = HashMap::new();
    let mut pinned: HashSet<String> = HashSet::new();
    for level in levels.iter().rev() {
        for pin in &level.settings.buttons {
            // As `snippets::same` compares them.
            if pinned.insert(crate::names::folded(pin.trim())) {
                buttons.push(Effective {
                    value: pin.clone(),
                    origin: level.origin.clone(),
                });
            }
        }
    }
    for level in levels {
        // A nearer forward that cannot be used is left out, and still
        // shadows one of its name set further up (#126): the user meant to
        // replace that one, never to fall back to it.
        for name in &level.settings.unusable_forwards {
            if let Some(at) = forward_at.remove(name.as_str()) {
                forwards[at] = None;
            }
        }
        for forward in &level.settings.forwards {
            if let Some(at) = forward_at.remove(forward.name.as_str()) {
                forwards[at] = None;
            }
            if !forward.is_off() {
                forward_at.insert(&forward.name, forwards.len());
                forwards.push(Some(Effective {
                    value: forward.clone(),
                    origin: level.origin.clone(),
                }));
            }
        }
        for link in &level.settings.web_links {
            let effective = Effective {
                value: link.clone(),
                origin: level.origin.clone(),
            };
            match link_at.entry(&link.name) {
                Entry::Occupied(at) => web_links[*at.get()] = effective,
                Entry::Vacant(at) => {
                    at.insert(web_links.len());
                    web_links.push(effective);
                }
            }
        }
        for tag in level.tags {
            match tag_at.entry(tag) {
                Entry::Occupied(at) => tags[*at.get()].origin = level.origin.clone(),
                Entry::Vacant(at) => {
                    at.insert(tags.len());
                    tags.push(Effective {
                        value: tag.clone(),
                        origin: level.origin.clone(),
                    });
                }
            }
        }
    }

    let connect_timeout = or_default(
        nearest(levels, |s| s.connect_timeout),
        DEFAULT_CONNECT_TIMEOUT_SECONDS,
    );
    let keepalive = nearest(levels, |s| s.keepalive);
    let keepalive_max = or_default(
        nearest(levels, |s| s.keepalive_max),
        as_sent(keepalive.as_ref()).default_max(Duration::from_secs(connect_timeout.value.into())),
    );

    EffectiveSettings {
        protocol: or_default(nearest(levels, |s| s.protocol), Protocol::Ssh),
        port: nearest(levels, |s| s.port),
        credential_profile: nearest(levels, |s| s.credential_profile.clone()),
        jump_host,
        unusable_jump_host,
        legacy_crypto: or_default(nearest(levels, |s| s.legacy_crypto), false),
        agent_forwarding: or_default(nearest(levels, |s| s.agent_forwarding), false),
        x11_forwarding: or_default(nearest(levels, |s| s.x11_forwarding), X11Forwarding::Off),
        answer_login: or_default(nearest(levels, |s| s.answer_login), false),
        enter_enable: or_default(nearest(levels, |s| s.enter_enable), false),
        connect_timeout,
        keepalive,
        keepalive_max,
        anti_idle: or_default(nearest(levels, |s| s.anti_idle), Interval::Off),
        anti_idle_send: nearest(levels, |s| s.anti_idle_send.clone()),
        break_sequence: nearest(levels, |s| s.break_sequence.clone()),
        logging: or_default(nearest(levels, |s| s.logging), true),
        verify_uploads: or_default(nearest(levels, |s| s.verify_uploads), true),
        auto_reconnect: or_default(nearest(levels, |s| s.auto_reconnect), false),
        log_timestamps: or_default(nearest(levels, |s| s.log_timestamps), false),
        log_time_zone: or_default(nearest(levels, |s| s.log_time_zone), LogTimeZone::default()),
        log_header: or_default(nearest(levels, |s| s.log_header), true),
        log_rotate_daily: or_default(nearest(levels, |s| s.log_rotate_daily), true),
        log_max_size: or_default(
            nearest(levels, |s| s.log_max_size),
            crate::logging::DEFAULT_LOG_MAX_SIZE_MIB,
        ),
        log_keep_days: or_default(nearest(levels, |s| s.log_keep_days), 0),
        log_raw: or_default(nearest(levels, |s| s.log_raw), false),
        log_actions: or_default(nearest(levels, |s| s.log_actions), true),
        backup_on_login: or_default(nearest(levels, |s| s.backup_on_login), false),
        backup_keep_versions: or_default(nearest(levels, |s| s.backup_keep_versions), 0),
        backup_keep_days: or_default(nearest(levels, |s| s.backup_keep_days), 0),
        // One that cannot be read may have said production (#514): a
        // question too many is the safe side.
        environment: nearest(levels, |s| {
            s.environment
                .or(s.unusable_environment.then_some(Environment::Production))
        }),
        paste_line_delay: or_default(nearest(levels, |s| s.paste_line_delay), 0),
        paste_wait_prompt: or_default(nearest(levels, |s| s.paste_wait_prompt), 0),
        terminal_type: or_default(
            nearest(levels, |s| s.terminal_type),
            TerminalType::default(),
        ),
        encoding: or_default(nearest(levels, |s| s.encoding), Encoding::default()),
        backspace: or_default(nearest(levels, |s| s.backspace), BackspaceKey::default()),
        delete_key: or_default(nearest(levels, |s| s.delete_key), DeleteKey::default()),
        enter_sends: or_default(nearest(levels, |s| s.enter_sends), EnterSends::default()),
        local_echo: or_default(nearest(levels, |s| s.local_echo), LocalEcho::default()),
        telnet_tls: or_default(
            nearest(levels, |s| {
                s.telnet_tls.or(s.unusable_telnet_tls.then_some(true))
            }),
            false,
        ),
        tls_ca_file: nearest(levels, |s| s.tls_ca_file.clone()),
        proxy,
        proxy_login: nearest(levels, |s| s.proxy_login.clone()),
        proxy_command,
        unusable_proxy,
        platform: nearest(levels, |s| s.platform.clone()),
        web_links,
        forwards: forwards.into_iter().flatten().collect(),
        buttons,
        serial: EffectiveSerial {
            port: nearest(levels, |s| s.serial.port.clone()),
            baud_rate: or_default(nearest(levels, |s| s.serial.baud_rate), DEFAULT_BAUD_RATE),
            data_bits: or_default(nearest(levels, |s| s.serial.data_bits), DEFAULT_DATA_BITS),
            parity: or_default(nearest(levels, |s| s.serial.parity), Parity::None),
            stop_bits: or_default(nearest(levels, |s| s.serial.stop_bits), DEFAULT_STOP_BITS),
            flow_control: or_default(
                nearest(levels, |s| s.serial.flow_control),
                FlowControl::None,
            ),
        },
        tags,
    }
}

// Reading.

/// What was read of the settings of a document, each key by itself.
struct ReadSettings {
    /// Without the keys that cannot be used.
    settings: Settings,
    /// Why each of those keys cannot be used.
    unusable: Vec<String>,
    /// Why each forward left out of `settings` cannot be (#126).
    forwards: Vec<String>,
}

/// The settings a document sets, every one as written: a forward that
/// cannot be used is an error (what an import checks).
pub(super) fn settings_from_document(document: &Mapping) -> Result<Settings, String> {
    let (settings, dropped) = settings_read(document)?;
    match dropped.into_iter().next() {
        Some(problem) => Err(problem),
        None => Ok(settings),
    }
}

/// The settings a host file sets, and the forwards left out of them, each
/// saying why. A forward that cannot be used is left out alone (#126), and
/// the workspace's problems name it; any other key that cannot be used is
/// an error, and the host is not loaded.
pub(super) fn settings_read(document: &Mapping) -> Result<(Settings, Vec<String>), String> {
    let read = read_each(document);
    match read.unusable.into_iter().next() {
        Some(problem) => Err(problem),
        None => Ok((read.settings, read.forwards)),
    }
}

/// The settings a folder settings file sets, and what was left out of
/// them, each saying why. A key that cannot be used is left out alone
/// (#514): the file's other settings (the environment, the jump host, the
/// credential profile) still count for every host below it.
pub(super) fn folder_settings_read(document: &Mapping) -> (Settings, Vec<String>) {
    let read = read_each(document);
    let mut problems: Vec<String> = read
        .unusable
        .into_iter()
        .map(|problem| {
            let about = |key: &str| problem.starts_with(&format!("`{key}` must "));
            if about(ENVIRONMENT) {
                format!("{problem}; {COUNTS_AS_PRODUCTION}")
            } else if about(TELNET_TLS) {
                format!("{problem}; until it is put right, it counts as true")
            } else if [JUMP_HOST, PROXY, PROXY_COMMAND]
                .iter()
                .any(|key| problem.starts_with(&format!("`{key}`")))
            {
                format!("{problem}; {REFUSES_BELOW}")
            } else if about(FORWARDS) {
                // The well-formed ones beside it are used.
                format!("{problem}; what is not one is left out, the rest of the file counts")
            } else {
                left_out(&problem)
            }
        })
        .collect();
    problems.extend(read.forwards);
    (read.settings, problems)
}

/// What an environment that cannot be read means for the hosts below.
pub(super) const COUNTS_AS_PRODUCTION: &str =
    "until it is put right, the hosts below count as production";

/// What a jump host or a proxy that cannot be read means for the hosts
/// below (#620).
pub(super) const REFUSES_BELOW: &str =
    "until it is put right, the hosts below are not connected to over the network, unless \
     something nearer sets its own: they could be reached around it";

/// [`REFUSES_BELOW`], of a file that names one somewhere and cannot be read.
pub(super) const MAY_REFUSE_BELOW: &str =
    "it names a jump host or a proxy, or may, so those hosts are not connected to over the \
     network either, unless something nearer sets its own";

/// Whether the text of a folder settings file that cannot be read as YAML
/// may set a jump host, and whether it may set a proxy (#620): it names
/// the key somewhere. Unknown (`None`) counts as both.
pub(super) fn may_set_a_way(text: Option<&str>) -> (bool, bool) {
    let names = |key: &str| text.is_none_or(|text| text.contains(key));
    (names(JUMP_HOST), names(PROXY))
}

/// `problem`, of one key of a folder settings file, and what it costs.
pub(super) fn left_out(problem: &str) -> String {
    format!("{problem}; it is left out, the rest of the file counts")
}

/// `read`'s value, or none with its error added to `unusable`.
fn usable<T: Default>(read: Result<T, String>, unusable: &mut Vec<String>) -> T {
    read.unwrap_or_else(|problem| {
        unusable.push(problem);
        T::default()
    })
}

/// Reads each setting of `document` by itself.
fn read_each(document: &Mapping) -> ReadSettings {
    let mut dropped = Vec::new();
    let mut errors = Vec::new();
    let unusable = &mut errors;
    let (forwards, unusable_forwards) = read_forwards(document, &mut dropped, unusable);
    let serial = match document.get(SERIAL) {
        None | Some(Value::Null) => SerialSettings::default(),
        Some(Value::Mapping(serial)) => serial_from_mapping(serial, unusable),
        Some(_) => {
            unusable.push(format!("`{SERIAL}` must map serial parameters to values"));
            SerialSettings::default()
        }
    };
    let (proxy, proxy_command) = (read_proxy(document), read_proxy_command(document));
    let mut unusable_proxy = proxy.is_err() || proxy_command.is_err();
    let mut proxy = usable(proxy, unusable);
    let mut proxy_command = usable(proxy_command, unusable);
    if proxy.is_some() && proxy_command.is_some() {
        unusable.push(both_proxies());
        (proxy, proxy_command) = (None, None);
        unusable_proxy = true;
    }
    let jump_host = optional_text(document, JUMP_HOST);
    let unusable_jump_host = jump_host.is_err();
    let environment = read_choice(
        document,
        ENVIRONMENT,
        Environment::parse,
        Environment::expected,
    );
    let unusable_environment = environment.is_err();
    let telnet_tls = read_flag(document, TELNET_TLS);
    let unusable_telnet_tls = telnet_tls.is_err();
    let settings = Settings {
        protocol: usable(
            read_choice(document, PROTOCOL, Protocol::parse, Protocol::expected),
            unusable,
        ),
        port: usable(read_port(document), unusable),
        credential_profile: usable(optional_text(document, CREDENTIAL_PROFILE), unusable),
        jump_host: usable(jump_host, unusable),
        unusable_jump_host,
        legacy_crypto: usable(read_flag(document, LEGACY_CRYPTO), unusable),
        agent_forwarding: usable(read_flag(document, AGENT_FORWARDING), unusable),
        x11_forwarding: usable(read_x11_forwarding(document), unusable),
        answer_login: usable(read_flag(document, ANSWER_LOGIN), unusable),
        enter_enable: usable(read_flag(document, ENTER_ENABLE), unusable),
        connect_timeout: usable(read_connect_timeout(document), unusable),
        keepalive: usable(read_interval(document, KEEPALIVE), unusable),
        keepalive_max: usable(read_keepalive_max(document), unusable),
        anti_idle: usable(read_interval(document, ANTI_IDLE), unusable),
        anti_idle_send: usable(
            read_typed_text(document, ANTI_IDLE_SEND, MAX_ANTI_IDLE_SEND_BYTES),
            unusable,
        ),
        break_sequence: usable(
            read_typed_text(document, BREAK_SEQUENCE, MAX_BREAK_SEQUENCE_BYTES),
            unusable,
        ),
        logging: usable(read_flag(document, LOGGING), unusable),
        verify_uploads: usable(read_on_off(document, VERIFY_UPLOADS), unusable),
        auto_reconnect: usable(read_flag(document, AUTO_RECONNECT), unusable),
        log_timestamps: usable(read_flag(document, LOG_TIMESTAMPS), unusable),
        log_time_zone: usable(
            read_choice(
                document,
                LOG_TIME_ZONE,
                LogTimeZone::parse,
                LogTimeZone::expected,
            ),
            unusable,
        ),
        log_header: usable(read_flag(document, LOG_HEADER), unusable),
        log_rotate_daily: usable(read_flag(document, LOG_ROTATE_DAILY), unusable),
        log_max_size: usable(read_log_max_size(document), unusable),
        log_keep_days: usable(
            read_keep(document, LOG_KEEP_DAYS, MAX_LOG_KEEP_DAYS, "days"),
            unusable,
        ),
        log_raw: usable(read_flag(document, LOG_RAW), unusable),
        log_actions: usable(read_flag(document, LOG_ACTIONS), unusable),
        backup_on_login: usable(read_flag(document, BACKUP_ON_LOGIN), unusable),
        backup_keep_versions: usable(
            read_keep(
                document,
                BACKUP_KEEP_VERSIONS,
                MAX_BACKUP_KEEP_VERSIONS,
                "versions",
            ),
            unusable,
        ),
        backup_keep_days: usable(
            read_keep(document, BACKUP_KEEP_DAYS, MAX_BACKUP_KEEP_DAYS, "days"),
            unusable,
        ),
        environment: usable(environment, unusable),
        unusable_environment,
        paste_line_delay: usable(read_paste_line_delay(document), unusable),
        paste_wait_prompt: usable(read_paste_wait_prompt(document), unusable),
        terminal_type: usable(
            read_choice(
                document,
                TERMINAL_TYPE,
                TerminalType::parse,
                TerminalType::expected,
            ),
            unusable,
        ),
        encoding: usable(
            read_choice(document, ENCODING, Encoding::parse, Encoding::expected),
            unusable,
        ),
        backspace: usable(
            read_choice(
                document,
                BACKSPACE,
                BackspaceKey::parse,
                BackspaceKey::expected,
            ),
            unusable,
        ),
        delete_key: usable(
            read_choice(document, DELETE_KEY, DeleteKey::parse, DeleteKey::expected),
            unusable,
        ),
        enter_sends: usable(
            read_choice(
                document,
                ENTER_SENDS,
                EnterSends::parse,
                EnterSends::expected,
            ),
            unusable,
        ),
        local_echo: usable(
            read_choice(document, LOCAL_ECHO, LocalEcho::parse, LocalEcho::expected),
            unusable,
        ),
        telnet_tls: usable(telnet_tls, unusable),
        unusable_telnet_tls,
        tls_ca_file: usable(detail_text(document, TLS_CA_FILE), unusable),
        proxy,
        proxy_login: usable(read_proxy_login(document), unusable),
        proxy_command,
        unusable_proxy,
        // Read as host files always did: a number is its text, blank unset.
        platform: usable(detail_text(document, PLATFORM), unusable),
        web_links: usable(read_web_links(document), unusable),
        forwards,
        unusable_forwards,
        buttons: usable(read_buttons(document), unusable),
        serial,
    };
    ReadSettings {
        settings,
        unusable: errors,
        forwards: dropped,
    }
}

/// An `x11_forwarding` setting (#687); `false` is `off`, as some YAML
/// readers turn an unquoted off into it.
fn read_x11_forwarding(document: &Mapping) -> Result<Option<X11Forwarding>, String> {
    if let Some(Value::Bool(false)) = document.get(X11_FORWARDING).map(plain) {
        return Ok(Some(X11Forwarding::Off));
    }
    read_choice(
        document,
        X11_FORWARDING,
        X11Forwarding::parse,
        X11Forwarding::expected,
    )
}

/// A `proxy` setting (#127), checked; `off` (or `false`, as some YAML
/// readers turn an unquoted off) kept as `off`.
fn read_proxy(document: &Mapping) -> Result<Option<String>, String> {
    let text = match document.get(PROXY).map(plain) {
        Some(Value::Bool(false)) => Some("off".to_owned()),
        _ => detail_text(document, PROXY)?,
    };
    text.map(|text| checked_proxy(&text).map_err(|problem| format!("`{PROXY}`: {problem}")))
        .transpose()
}

/// A proxy setting as it is kept: `off`, or the proxy as written (its
/// scheme in lower case); else why it cannot be one.
fn checked_proxy(text: &str) -> Result<String, String> {
    Ok(match crate::session::ProxySetting::parse(text)? {
        crate::session::ProxySetting::Off => "off".to_owned(),
        crate::session::ProxySetting::Through(address) => address.to_string(),
    })
}

/// A `proxy_command` setting (#127), checked, kept as written (trimmed).
fn read_proxy_command(document: &Mapping) -> Result<Option<String>, String> {
    let text = detail_text(document, PROXY_COMMAND)?;
    if let Some(text) = &text {
        crate::session::ProxyCommandSpec::parse(text)
            .map_err(|problem| format!("`{PROXY_COMMAND}`: {problem}"))?;
    }
    Ok(text.map(|text| text.trim().to_owned()))
}

/// Why `proxy` and `proxy_command` are not set together.
fn both_proxies() -> String {
    format!(
        "`{PROXY}` and `{PROXY_COMMAND}` are not set together: the first hop goes through one or the other"
    )
}

/// A `proxy_login` setting (#127): the name of a secret.
fn read_proxy_login(document: &Mapping) -> Result<Option<String>, String> {
    let name = optional_text(document, PROXY_LOGIN)?;
    if let Some(name) = &name {
        crate::credentials::validate_secret_name(name)
            .map_err(|problem| format!("`{PROXY_LOGIN}` names no secret: {problem}"))?;
    }
    Ok(name)
}

pub(super) fn read_port(document: &Mapping) -> Result<Option<u16>, String> {
    let error = || format!("`{PORT}` must be a number from 1 to 65535");
    match document.get(PORT).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port != 0)
            .map(Some)
            .ok_or_else(error),
        Some(_) => Err(error()),
    }
}

fn read_connect_timeout(document: &Mapping) -> Result<Option<u32>, String> {
    let error = || connect_timeout_error(&format!("`{CONNECT_TIMEOUT}`"));
    match document.get(CONNECT_TIMEOUT).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|seconds| (1..=u64::from(MAX_CONNECT_TIMEOUT_SECONDS)).contains(seconds))
            .map(|seconds| Some(seconds as u32))
            .ok_or_else(error),
        Some(_) => Err(error()),
    }
}

fn connect_timeout_error(what: &str) -> String {
    format!("{what} must be a number of seconds from 1 to {MAX_CONNECT_TIMEOUT_SECONDS}")
}

fn interval_error(what: &str) -> String {
    format!("{what} must be a number of seconds from 1 to {MAX_INTERVAL_SECONDS}, or off")
}

fn read_interval(document: &Mapping, key: &str) -> Result<Option<Interval>, String> {
    let error = || interval_error(&format!("`{key}`"));
    match document.get(key).map(plain) {
        None | Some(Value::Null) => Ok(None),
        // YAML turns an unquoted `off` into false in some readers: both mean off.
        Some(Value::Bool(false)) => Ok(Some(Interval::Off)),
        Some(Value::String(text)) if text.trim().eq_ignore_ascii_case("off") => {
            Ok(Some(Interval::Off))
        }
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|seconds| u32::try_from(seconds).ok())
            .map(Interval::Seconds)
            .filter(|interval| interval.is_valid())
            .map(Some)
            .ok_or_else(error),
        Some(_) => Err(error()),
    }
}

fn keepalive_max_error(what: &str) -> String {
    format!("{what} must be a number from 1 to {MAX_KEEPALIVE_MAX}")
}

fn read_keepalive_max(document: &Mapping) -> Result<Option<u32>, String> {
    let error = || keepalive_max_error(&format!("`{KEEPALIVE_MAX}`"));
    match document.get(KEEPALIVE_MAX).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|count| (1..=u64::from(MAX_KEEPALIVE_MAX)).contains(count))
            .map(|count| Some(count as u32))
            .ok_or_else(error),
        Some(_) => Err(error()),
    }
}

fn typed_text_error(what: &str, most: usize) -> String {
    format!("{what} must be text of at most {most} bytes")
}

/// Text typed into the device. Read as written, not trimmed: a space is a
/// valid string.
fn read_typed_text(document: &Mapping, key: &str, most: usize) -> Result<Option<String>, String> {
    match document.get(key).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.is_empty() => Ok(None),
        Some(Value::String(text)) if text.len() <= most => Ok(Some(text.clone())),
        Some(_) => Err(typed_text_error(&format!("`{key}`"), most)),
    }
}

fn read_keep(document: &Mapping, key: &str, max: u32, unit: &str) -> Result<Option<u32>, String> {
    let error = || keep_error(&format!("`{key}`"), max, unit);
    match document.get(key).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|count| *count <= u64::from(max))
            .map(|count| Some(count as u32))
            .ok_or_else(error),
        Some(_) => Err(error()),
    }
}

fn log_max_size_error(what: &str) -> String {
    format!("{what} must be a number of MiB from 0 (no limit) to {MAX_LOG_MAX_SIZE_MIB}")
}

fn read_log_max_size(document: &Mapping) -> Result<Option<u32>, String> {
    let error = || log_max_size_error(&format!("`{LOG_MAX_SIZE}`"));
    match document.get(LOG_MAX_SIZE).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|mib| *mib <= u64::from(MAX_LOG_MAX_SIZE_MIB))
            .map(|mib| Some(mib as u32))
            .ok_or_else(error),
        Some(_) => Err(error()),
    }
}

fn keep_error(what: &str, max: u32, unit: &str) -> String {
    format!("{what} must be a number of {unit} from 0 (keep all) to {max}")
}

fn read_paste_line_delay(document: &Mapping) -> Result<Option<u32>, String> {
    let error = || paste_line_delay_error(&format!("`{PASTE_LINE_DELAY}`"));
    match document.get(PASTE_LINE_DELAY).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|ms| *ms <= u64::from(MAX_PASTE_LINE_DELAY_MS))
            .map(|ms| Some(ms as u32))
            .ok_or_else(error),
        Some(_) => Err(error()),
    }
}

fn paste_line_delay_error(what: &str) -> String {
    format!("{what} must be a number of milliseconds from 0 to {MAX_PASTE_LINE_DELAY_MS}")
}

fn read_paste_wait_prompt(document: &Mapping) -> Result<Option<u32>, String> {
    let error = || paste_wait_prompt_error(&format!("`{PASTE_WAIT_PROMPT}`"));
    match document.get(PASTE_WAIT_PROMPT).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|secs| *secs <= u64::from(MAX_PASTE_WAIT_PROMPT_SECS))
            .map(|secs| Some(secs as u32))
            .ok_or_else(error),
        Some(_) => Err(error()),
    }
}

fn paste_wait_prompt_error(what: &str) -> String {
    format!(
        "{what} must be a number of seconds from 0 (do not wait) to {MAX_PASTE_WAIT_PROMPT_SECS}"
    )
}

/// The serial parameters of `serial`, each read by itself; why one cannot
/// be used is added to `unusable`.
fn serial_from_mapping(serial: &Mapping, unusable: &mut Vec<String>) -> SerialSettings {
    let key = |name: &str| format!("{SERIAL}.{name}");
    let number = |name: &str, low: u64, high: u64| -> Result<Option<u64>, String> {
        match serial.get(name).map(plain) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(number)) => number
                .as_u64()
                .filter(|n| (low..=high).contains(n))
                .map(Some)
                .ok_or(()),
            Some(_) => Err(()),
        }
        .map_err(|()| {
            if high == u64::from(u32::MAX) {
                format!("`{}` must be a positive whole number", key(name))
            } else if high - low == 1 {
                format!("`{}` must be {low} or {high}", key(name))
            } else {
                format!("`{}` must be a number from {low} to {high}", key(name))
            }
        })
    };
    let port_error = || format!("`{}` {SERIAL_PORT_RULE}", key(SERIAL_PORT));
    // Only a port's name, of either system (#90): the file may be shared
    // between Windows and Linux computers.
    let port = match optional_text(serial, SERIAL_PORT) {
        Ok(port) if port.as_deref().is_none_or(PortNameRule::fits_any) => Ok(port),
        _ => Err(port_error()),
    };
    SerialSettings {
        port: usable(port, unusable),
        baud_rate: usable(number(BAUD_RATE, 1, u64::from(u32::MAX)), unusable).map(|n| n as u32),
        data_bits: usable(number(DATA_BITS, 5, 8), unusable).map(|n| n as u8),
        parity: usable(
            read_choice(serial, PARITY, Parity::parse, Parity::expected)
                .map_err(|_| format!("`{}` must be {}", key(PARITY), Parity::expected())),
            unusable,
        ),
        stop_bits: usable(number(STOP_BITS, 1, 2), unusable).map(|n| n as u8),
        flow_control: usable(
            read_choice(
                serial,
                FLOW_CONTROL,
                FlowControl::parse,
                FlowControl::expected,
            )
            .map_err(|_| {
                format!(
                    "`{}` must be {}",
                    key(FLOW_CONTROL),
                    FlowControl::expected()
                )
            }),
            unusable,
        ),
    }
}

fn read_choice<T>(
    document: &Mapping,
    key: &str,
    parse: fn(&str) -> Option<T>,
    expected: fn() -> String,
) -> Result<Option<T>, String> {
    match document.get(key).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => parse(text.trim())
            .map(Some)
            .ok_or_else(|| format!("`{key}` must be {}", expected())),
        Some(_) => Err(format!("`{key}` must be {}", expected())),
    }
}

fn read_flag(document: &Mapping, key: &str) -> Result<Option<bool>, String> {
    match document.get(key).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(format!("`{key}` must be true or false")),
    }
}

/// A flag written `true`/`false` or `on`/`off` (`verify_uploads: off`).
fn read_on_off(document: &Mapping, key: &str) -> Result<Option<bool>, String> {
    match document.get(key).map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(Value::String(text)) if text.trim().eq_ignore_ascii_case("off") => Ok(Some(false)),
        Some(Value::String(text)) if text.trim().eq_ignore_ascii_case("on") => Ok(Some(true)),
        Some(_) => Err(format!("`{key}` must be on or off")),
    }
}

fn read_web_links(document: &Mapping) -> Result<Vec<WebLink>, String> {
    let error = || format!("`{WEB_LINKS}` must map link names to URLs");
    match document.get(WEB_LINKS) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Mapping(links)) => links
            .iter()
            .map(|(name, url)| match (name, url) {
                (Value::String(name), Value::String(url))
                    if !name.trim().is_empty() && !url.trim().is_empty() =>
                {
                    Ok(WebLink::new(name.trim(), url.trim()))
                }
                _ => Err(error()),
            })
            .collect(),
        Some(_) => Err(error()),
    }
}

fn read_buttons(document: &Mapping) -> Result<Vec<String>, String> {
    match document.get(BUTTONS) {
        None => Ok(Vec::new()),
        Some(value) => super::buttons::names(value)
            .map_err(|()| format!("`{BUTTONS}` must be a snippet name or a list of names")),
    }
}

/// The forwards a document sets, and the names of those that cannot be
/// used. One that cannot be used (an odd target host, a port out of range)
/// is left out, never opened, and said in `dropped`; one that is not a
/// name and its text, or a `forwards` that is no mapping, is left out and
/// said in `errors`.
fn read_forwards(
    document: &Mapping,
    dropped: &mut Vec<String>,
    errors: &mut Vec<String>,
) -> (Vec<ForwardSetting>, Vec<String>) {
    let mut read = Vec::new();
    let mut unusable = Vec::new();
    let mut malformed = false;
    match document.get(FORWARDS) {
        None | Some(Value::Null) => {}
        Some(Value::Mapping(forwards)) => {
            for (name, forward) in forwards {
                match (name, forward) {
                    (Value::String(name), Value::String(forward)) if !name.trim().is_empty() => {
                        let setting = ForwardSetting::new(name.trim(), forward.trim());
                        match setting.port_forward() {
                            Some(Err(problem)) => {
                                dropped.push(format!(
                                    "forward `{}` is left out, never opened: {problem}",
                                    setting.name.escape_default()
                                ));
                                unusable.push(setting.name);
                            }
                            _ => read.push(setting),
                        }
                    }
                    (name, _) => {
                        malformed = true;
                        unusable.extend(name.as_str().map(|name| name.trim().to_owned()));
                    }
                }
            }
        }
        Some(_) => malformed = true,
    }
    if malformed {
        errors.push(format!(
            "`{FORWARDS}` must map forward names to forwards, such as `gui: L 8443:10.0.0.1:443` \
             or `proxy: D 1080`"
        ));
    }
    (read, unusable)
}

// Writing.

/// `forwards` as they are written (to a settings file, or kept as the
/// user's own on this computer, #126): names and forwards trimmed, a row
/// with neither dropped, each checked ([`ForwardSetting::port_forward`]),
/// each name once. `off` (dropping a forward set further up) only where
/// `off_allowed`. The error says which forward is wrong and why.
pub fn checked_forwards(
    forwards: &[ForwardSetting],
    off_allowed: bool,
) -> Result<Vec<ForwardSetting>, String> {
    let mut checked: Vec<ForwardSetting> = Vec::new();
    let mut names = HashSet::new();
    for forward in forwards {
        let forward = ForwardSetting::new(forward.name.trim(), forward.forward.trim());
        match (forward.name.is_empty(), forward.forward.is_empty()) {
            (true, true) => continue,
            (true, false) => return Err("a forward has no name".into()),
            (false, true) => {
                return Err(format!(
                    "forward `{}` says nothing to forward",
                    forward.name
                ))
            }
            (false, false) => {}
        }
        if forward.name.chars().any(char::is_control) {
            return Err(format!(
                "forward `{}`: a name cannot hold a line break or other control character",
                forward.name.escape_default()
            ));
        }
        if forward.is_off() && !off_allowed {
            return Err(format!(
                "forward `{}`: `off` drops a forward set in a folder above; give one of your own \
                 as `L`, `D` or `R`",
                forward.name
            ));
        }
        if let Some(Err(problem)) = forward.port_forward() {
            return Err(format!("forward `{}`: {problem}", forward.name));
        }
        if !names.insert(forward.name.clone()) {
            return Err(format!("forward `{}` appears twice", forward.name));
        }
        checked.push(forward);
    }
    Ok(checked)
}

/// `edit`'s settings, cleaned up (text trimmed, blank text unset) and
/// checked.
fn checked(edit: &Settings) -> Result<Settings, EditError> {
    let invalid = |message: &str| Err(EditError::Invalid(message.into()));
    if edit.port == Some(0) {
        return invalid("the port must be a number from 1 to 65535");
    }
    if normalize(edit.serial.port.as_deref()).is_some_and(|port| !PortNameRule::fits_any(&port)) {
        return Err(EditError::Invalid(format!(
            "the serial port {SERIAL_PORT_RULE}"
        )));
    }
    if edit
        .connect_timeout
        .is_some_and(|seconds| !(1..=MAX_CONNECT_TIMEOUT_SECONDS).contains(&seconds))
    {
        return Err(EditError::Invalid(connect_timeout_error(
            "the connect timeout",
        )));
    }
    for (interval, what) in [
        (edit.keepalive, "the keepalive"),
        (edit.anti_idle, "the anti-idle interval"),
    ] {
        if interval.is_some_and(|interval| !interval.is_valid()) {
            return Err(EditError::Invalid(interval_error(what)));
        }
    }
    if edit
        .keepalive_max
        .is_some_and(|count| !(1..=MAX_KEEPALIVE_MAX).contains(&count))
    {
        return Err(EditError::Invalid(keepalive_max_error(
            "the number of keepalives that may go unanswered",
        )));
    }
    for (what, text, most) in [
        (
            "the anti-idle string",
            &edit.anti_idle_send,
            MAX_ANTI_IDLE_SEND_BYTES,
        ),
        (
            "the break sequence",
            &edit.break_sequence,
            MAX_BREAK_SEQUENCE_BYTES,
        ),
    ] {
        if text.as_ref().is_some_and(|text| text.len() > most) {
            return Err(EditError::Invalid(typed_text_error(what, most)));
        }
    }
    if edit
        .paste_line_delay
        .is_some_and(|ms| ms > MAX_PASTE_LINE_DELAY_MS)
    {
        return Err(EditError::Invalid(paste_line_delay_error(
            "the paste line delay",
        )));
    }
    if edit
        .paste_wait_prompt
        .is_some_and(|secs| secs > MAX_PASTE_WAIT_PROMPT_SECS)
    {
        return Err(EditError::Invalid(paste_wait_prompt_error(
            "the paste wait for the prompt",
        )));
    }
    for (value, max, unit, what) in [
        (
            edit.backup_keep_versions,
            MAX_BACKUP_KEEP_VERSIONS,
            "versions",
            "the number of backup versions to keep",
        ),
        (
            edit.backup_keep_days,
            MAX_BACKUP_KEEP_DAYS,
            "days",
            "the number of days to keep backup versions",
        ),
        (
            edit.log_keep_days,
            MAX_LOG_KEEP_DAYS,
            "days",
            "the number of days to keep session logs",
        ),
    ] {
        if value.is_some_and(|count| count > max) {
            return Err(EditError::Invalid(keep_error(what, max, unit)));
        }
    }
    if edit
        .log_max_size
        .is_some_and(|mib| mib > MAX_LOG_MAX_SIZE_MIB)
    {
        return Err(EditError::Invalid(log_max_size_error(
            "the size at which a session log starts a new file",
        )));
    }
    let proxy = normalize(edit.proxy.as_deref())
        .map(|text| checked_proxy(&text))
        .transpose()
        .map_err(|problem| EditError::Invalid(format!("the proxy: {problem}")))?;
    let proxy_login = normalize(edit.proxy_login.as_deref());
    if let Some(name) = &proxy_login {
        crate::credentials::validate_secret_name(name).map_err(|problem| {
            EditError::Invalid(format!("the proxy login names no secret: {problem}"))
        })?;
    }
    let proxy_command = normalize(edit.proxy_command.as_deref());
    if let Some(text) = &proxy_command {
        crate::session::ProxyCommandSpec::parse(text)
            .map_err(|problem| EditError::Invalid(format!("the proxy command: {problem}")))?;
    }
    if proxy.is_some() && proxy_command.is_some() {
        return Err(EditError::Invalid(both_proxies()));
    }
    let serial = &edit.serial;
    if serial.baud_rate == Some(0) {
        return invalid("the baud rate must be a positive whole number");
    }
    if serial
        .data_bits
        .is_some_and(|bits| !(5..=8).contains(&bits))
    {
        return invalid("data bits must be a number from 5 to 8");
    }
    if serial
        .stop_bits
        .is_some_and(|bits| !(1..=2).contains(&bits))
    {
        return invalid("stop bits must be 1 or 2");
    }
    let mut web_links: Vec<WebLink> = Vec::new();
    let mut names = HashSet::new();
    for link in &edit.web_links {
        let link = WebLink::new(link.name.trim(), link.url.trim());
        match (link.name.is_empty(), link.url.is_empty()) {
            (true, true) => continue,
            (true, false) => return invalid("a web link has a URL but no name"),
            (false, true) => {
                return Err(EditError::Invalid(format!(
                    "web link `{}` has no URL",
                    link.name
                )))
            }
            (false, false) => {}
        }
        if !names.insert(link.name.clone()) {
            return Err(EditError::Invalid(format!(
                "web link `{}` appears twice",
                link.name
            )));
        }
        web_links.push(link);
    }
    let forwards = checked_forwards(&edit.forwards, true).map_err(EditError::Invalid)?;
    Ok(Settings {
        credential_profile: normalize(edit.credential_profile.as_deref()),
        jump_host: normalize(edit.jump_host.as_deref()),
        platform: normalize(edit.platform.as_deref()),
        tls_ca_file: normalize(edit.tls_ca_file.as_deref()),
        proxy,
        proxy_login,
        proxy_command,
        anti_idle_send: edit.anti_idle_send.clone().filter(|text| !text.is_empty()),
        break_sequence: edit.break_sequence.clone().filter(|text| !text.is_empty()),
        web_links,
        forwards,
        unusable_forwards: Vec::new(),
        unusable_environment: false,
        unusable_telnet_tls: false,
        unusable_jump_host: false,
        unusable_proxy: false,
        buttons: super::buttons::clean(&edit.buttons),
        serial: SerialSettings {
            port: normalize(edit.serial.port.as_deref()),
            ..edit.serial.clone()
        },
        ..edit.clone()
    })
}

/// Whether `edit` changes a setting of `shown` that `now` has changed too, to
/// another value: the one written would undo the other (#596). Fails if `edit`
/// cannot be saved.
pub(super) fn both_changed(
    shown: &Settings,
    edit: &Settings,
    now: &Settings,
) -> Result<bool, EditError> {
    fn apart<T: PartialEq>(shown: &T, edit: &T, now: &T) -> bool {
        edit != shown && now != shown && now != edit
    }
    /// Setting by setting; the serial line's parameters each by themselves.
    fn any_apart(shown: &Json, edit: &Json, now: &Json) -> bool {
        let (Json::Object(fields), Json::Object(edited)) = (shown, edit) else {
            return apart(shown, edit, now);
        };
        let keys: BTreeSet<&String> = fields.keys().chain(edited.keys()).collect();
        keys.into_iter()
            .any(|key| any_apart(&shown[key], &edit[key], &now[key]))
    }
    let edit = checked(edit)?;
    let told = |settings: &Settings| {
        serde_json::to_value(settings).map_err(|error| EditError::Invalid(error.to_string()))
    };
    // One file sets a proxy or a proxy command, never both, so the two count
    // as one setting.
    let way = |settings: &Settings| (settings.proxy.clone(), settings.proxy_command.clone());
    Ok(any_apart(&told(shown)?, &told(&edit)?, &told(now)?)
        || apart(&way(shown), &way(&edit), &way(now)))
}

/// Applies `edit`'s settings to `document`, which holds `current`; only
/// changed settings are touched. `set` puts a key in its place.
pub(super) fn apply_settings(
    document: &mut Mapping,
    current: &Settings,
    edit: &Settings,
    set: fn(&mut Mapping, &str, Value),
) -> Result<(), EditError> {
    let edit = checked(edit)?;
    // Setting one of the two puts right a file where neither could be read
    // (#620): what is left of the other would keep it so. An edit of
    // anything else leaves both as written.
    if current.unusable_proxy {
        if edit.proxy.is_some() && edit.proxy != current.proxy {
            document.shift_remove(PROXY_COMMAND);
        } else if edit.proxy_command.is_some() && edit.proxy_command != current.proxy_command {
            document.shift_remove(PROXY);
        }
    }
    let mut update = |key: &str, old: Option<Value>, new: Option<Value>| {
        if old == new {
            return;
        }
        match new {
            Some(value) => set(document, key, value),
            None => {
                document.shift_remove(key);
            }
        }
    };
    let text = |value: Option<&'static str>| value.map(Value::from);
    update(
        PROTOCOL,
        text(current.protocol.map(Protocol::as_str)),
        text(edit.protocol.map(Protocol::as_str)),
    );
    update(
        PORT,
        current.port.map(Value::from),
        edit.port.map(Value::from),
    );
    update(
        CONNECT_TIMEOUT,
        current.connect_timeout.map(Value::from),
        edit.connect_timeout.map(Value::from),
    );
    let interval = |value: Option<Interval>| {
        value.map(|interval| match interval {
            Interval::Off => Value::from("off"),
            Interval::Seconds(seconds) => Value::from(seconds),
        })
    };
    update(
        KEEPALIVE,
        interval(current.keepalive),
        interval(edit.keepalive),
    );
    update(
        KEEPALIVE_MAX,
        current.keepalive_max.map(Value::from),
        edit.keepalive_max.map(Value::from),
    );
    update(
        ANTI_IDLE,
        interval(current.anti_idle),
        interval(edit.anti_idle),
    );
    update(
        ANTI_IDLE_SEND,
        current.anti_idle_send.clone().map(Value::from),
        edit.anti_idle_send.clone().map(Value::from),
    );
    update(
        BREAK_SEQUENCE,
        current.break_sequence.clone().map(Value::from),
        edit.break_sequence.clone().map(Value::from),
    );
    for (key, old, new) in [
        (
            CREDENTIAL_PROFILE,
            &current.credential_profile,
            &edit.credential_profile,
        ),
        (JUMP_HOST, &current.jump_host, &edit.jump_host),
        (PLATFORM, &current.platform, &edit.platform),
        (TLS_CA_FILE, &current.tls_ca_file, &edit.tls_ca_file),
        (PROXY, &current.proxy, &edit.proxy),
        (PROXY_LOGIN, &current.proxy_login, &edit.proxy_login),
        (PROXY_COMMAND, &current.proxy_command, &edit.proxy_command),
    ] {
        update(
            key,
            old.clone().map(Value::from),
            new.clone().map(Value::from),
        );
    }
    for (key, old, new) in [
        (LEGACY_CRYPTO, current.legacy_crypto, edit.legacy_crypto),
        (TELNET_TLS, current.telnet_tls, edit.telnet_tls),
        (
            AGENT_FORWARDING,
            current.agent_forwarding,
            edit.agent_forwarding,
        ),
        (ANSWER_LOGIN, current.answer_login, edit.answer_login),
        (ENTER_ENABLE, current.enter_enable, edit.enter_enable),
        (LOGGING, current.logging, edit.logging),
        (VERIFY_UPLOADS, current.verify_uploads, edit.verify_uploads),
        (AUTO_RECONNECT, current.auto_reconnect, edit.auto_reconnect),
        (LOG_TIMESTAMPS, current.log_timestamps, edit.log_timestamps),
        (LOG_HEADER, current.log_header, edit.log_header),
        (LOG_ACTIONS, current.log_actions, edit.log_actions),
        (
            LOG_ROTATE_DAILY,
            current.log_rotate_daily,
            edit.log_rotate_daily,
        ),
        (LOG_RAW, current.log_raw, edit.log_raw),
        (
            BACKUP_ON_LOGIN,
            current.backup_on_login,
            edit.backup_on_login,
        ),
    ] {
        update(key, old.map(Value::from), new.map(Value::from));
    }
    update(
        BACKUP_KEEP_VERSIONS,
        current.backup_keep_versions.map(Value::from),
        edit.backup_keep_versions.map(Value::from),
    );
    update(
        BACKUP_KEEP_DAYS,
        current.backup_keep_days.map(Value::from),
        edit.backup_keep_days.map(Value::from),
    );
    update(
        LOG_MAX_SIZE,
        current.log_max_size.map(Value::from),
        edit.log_max_size.map(Value::from),
    );
    update(
        LOG_KEEP_DAYS,
        current.log_keep_days.map(Value::from),
        edit.log_keep_days.map(Value::from),
    );
    update(
        ENVIRONMENT,
        text(current.environment.map(Environment::as_str)),
        text(edit.environment.map(Environment::as_str)),
    );
    update(
        ENCODING,
        text(current.encoding.map(Encoding::as_str)),
        text(edit.encoding.map(Encoding::as_str)),
    );
    update(
        LOG_TIME_ZONE,
        text(current.log_time_zone.map(LogTimeZone::as_str)),
        text(edit.log_time_zone.map(LogTimeZone::as_str)),
    );
    update(
        BACKSPACE,
        text(current.backspace.map(BackspaceKey::as_str)),
        text(edit.backspace.map(BackspaceKey::as_str)),
    );
    update(
        DELETE_KEY,
        text(current.delete_key.map(DeleteKey::as_str)),
        text(edit.delete_key.map(DeleteKey::as_str)),
    );
    update(
        ENTER_SENDS,
        text(current.enter_sends.map(EnterSends::as_str)),
        text(edit.enter_sends.map(EnterSends::as_str)),
    );
    update(
        LOCAL_ECHO,
        text(current.local_echo.map(LocalEcho::as_str)),
        text(edit.local_echo.map(LocalEcho::as_str)),
    );
    update(
        X11_FORWARDING,
        text(current.x11_forwarding.map(X11Forwarding::as_str)),
        text(edit.x11_forwarding.map(X11Forwarding::as_str)),
    );
    update(
        TERMINAL_TYPE,
        text(current.terminal_type.map(TerminalType::as_str)),
        text(edit.terminal_type.map(TerminalType::as_str)),
    );
    update(
        PASTE_LINE_DELAY,
        current.paste_line_delay.map(Value::from),
        edit.paste_line_delay.map(Value::from),
    );
    update(
        PASTE_WAIT_PROMPT,
        current.paste_wait_prompt.map(Value::from),
        edit.paste_wait_prompt.map(Value::from),
    );

    if edit.serial != current.serial {
        let mut serial = document
            .get(SERIAL)
            .and_then(Value::as_mapping)
            .cloned()
            .unwrap_or_default();
        let parameters = |serial: &SerialSettings| -> [(&'static str, Option<Value>); 6] {
            [
                (SERIAL_PORT, serial.port.clone().map(Value::from)),
                (BAUD_RATE, serial.baud_rate.map(Value::from)),
                (DATA_BITS, serial.data_bits.map(Value::from)),
                (PARITY, text(serial.parity.map(Parity::as_str))),
                (STOP_BITS, serial.stop_bits.map(Value::from)),
                (
                    FLOW_CONTROL,
                    text(serial.flow_control.map(FlowControl::as_str)),
                ),
            ]
        };
        let old = parameters(&current.serial);
        for ((key, value), (_, old)) in parameters(&edit.serial).into_iter().zip(old) {
            // One left as it is keeps its exact form, also when it cannot
            // be used and so is in neither (#514).
            if value == old {
                continue;
            }
            match value {
                Some(value) => {
                    serial.insert(key.into(), value);
                }
                None => {
                    serial.shift_remove(key);
                }
            }
        }
        if serial.is_empty() {
            document.shift_remove(SERIAL);
        } else {
            set(document, SERIAL, Value::Mapping(serial));
        }
    }

    if edit.web_links != current.web_links {
        if edit.web_links.is_empty() {
            document.shift_remove(WEB_LINKS);
        } else {
            let links = edit
                .web_links
                .into_iter()
                .map(|link| (link.name.into(), link.url.into()))
                .collect();
            set(document, WEB_LINKS, Value::Mapping(links));
        }
    }

    if edit.buttons != current.buttons {
        if edit.buttons.is_empty() {
            document.shift_remove(BUTTONS);
        } else {
            let pins = edit.buttons.iter().map(|name| Value::from(name.as_str()));
            set(document, BUTTONS, Value::Sequence(pins.collect()));
        }
    }

    if edit.forwards != current.forwards {
        // A forward the file sets that cannot be used was left out when it
        // was read (#126), so neither `current` nor the edit holds it: it
        // stays in the file as written, still named among the problems,
        // unless the edit sets a forward of its name.
        let names: HashSet<&str> = edit.forwards.iter().map(|f| f.name.as_str()).collect();
        let unusable = unusable_forwards(document)
            .into_iter()
            .filter(|(name, _)| !names.contains(name.as_str()));
        let forwards: Mapping = edit
            .forwards
            .iter()
            .map(|forward| {
                (
                    Value::from(forward.name.as_str()),
                    Value::from(forward.forward.as_str()),
                )
            })
            .chain(unusable.map(|(_, entry)| entry))
            .collect();
        if forwards.is_empty() {
            document.shift_remove(FORWARDS);
        } else {
            set(document, FORWARDS, Value::Mapping(forwards));
        }
    }
    Ok(())
}

/// The forwards `document` sets that cannot be used ([`read_forwards`]
/// leaves them out): each one's name, trimmed, and its entry as written.
fn unusable_forwards(document: &Mapping) -> Vec<(String, (Value, Value))> {
    let Some(Value::Mapping(forwards)) = document.get(FORWARDS) else {
        return Vec::new();
    };
    forwards
        .iter()
        .filter_map(|(name, forward)| match (name, forward) {
            (Value::String(text), Value::String(spec)) if !text.trim().is_empty() => {
                let setting = ForwardSetting::new(text.trim(), spec.trim());
                matches!(setting.port_forward(), Some(Err(_)))
                    .then(|| (setting.name, (name.clone(), forward.clone())))
            }
            // Not a name and its text at all.
            _ => Some((
                name.as_str().unwrap_or_default().trim().to_owned(),
                (name.clone(), forward.clone()),
            )),
        })
        .collect()
}
