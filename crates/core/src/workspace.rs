//! Workspaces: an inventory stored as a folder of YAML files.
//!
//! Directories are the hierarchy. Each host is one YAML file (`*.yaml` or
//! `*.yml`), so that edits to different hosts never conflict in git. Each
//! directory may hold one settings file, [`FOLDER_SETTINGS_FILE`]. Other
//! files whose name starts with `_` are reserved for workspace-wide
//! definitions and are not hosts; hidden entries (a leading `.`, such as
//! `.git`) and files of other types are ignored.
//!
//! The files are the only source of truth. Loading never stops at a bad
//! file: each one becomes a [`Problem`] naming the file, and the rest of the
//! workspace loads.
//!
//! Edits (creating, renaming, moving and deleting folders and hosts, saving
//! a host's fields, a folder's description, tags and settings) go straight
//! to the files, and
//! the workspace reloads its tree afterwards. Files are written so that git
//! diffs show only real changes: keys the app does not change keep their
//! place and their exact value, new built-in keys take a fixed place
//! ([`HOST_KEY_ORDER`]), and saving a host with nothing changed leaves its
//! file untouched.
//!
//! The workspace keeps a search index over its hosts ([`Workspace::search`]),
//! rebuilt from the files every time it loads, and the saved filters of its
//! [`FILTERS_FILE`] ([`Workspace::filters`]).
//!
//! Changes made outside the app are picked up by watching the folder
//! ([`WorkspaceWatcher`]) and calling [`Workspace::refresh`].

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_norway::{Mapping, Value};

use crate::guard::CommandGuard;
use crate::highlight::{HighlightRule, Highlighter, ListedRule};
use crate::import::netbox::{shared_ids, synced_as};
use crate::names;
use crate::plain_file;
use crate::platform::{ListedPlatform, PlatformDefinition, PlatformName};
use crate::policy::{self, OpenWorkspace};
use crate::session::{
    AntiIdle, AntiIdleText, BreakSequence, Keepalive, ProxyAddress, ProxyCommandSpec, ProxyRoute,
    ProxySetting, SerialParameters, SerialTarget, SshAuth, SshTarget, TelnetTarget, TelnetTls,
    X11Kind, DEFAULT_SSH_PORT, DEFAULT_TELNET_PORT, DEFAULT_TELNET_TLS_PORT,
};
use crate::template::{MissingVariables, Unfilled, Variables};

mod bulk;
mod buttons;
mod checks;
pub(crate) mod depth;
mod discard;
mod entries;
mod filters;
#[cfg(any(test, fuzzing))]
pub(crate) mod fuzzed;
mod highlights;
mod identity;
pub(crate) mod import;
mod in_place;
mod jobs;
mod jumps;
mod kind;
mod made_for;
mod misspelt;
mod moves;
mod no_replace;
mod patterns;
mod platforms;
mod reach;
mod roles;
mod scripts;
mod search;
mod settings;
mod snippets;
mod watch;
mod web_links;
pub(crate) mod written;

use crate::checks::CheckRule;
use crate::paste::PasteSafety;
pub use bulk::{
    ConnectPlan, HostFailure, HostSelection, HostsDeleted, SettingEdit, SettingPlan,
    SettingWritten, CONNECT_ASK_ABOVE,
};
pub use buttons::{ButtonSnippet, ButtonSource, HostButton, BUTTONS_FILE};
pub(crate) use checks::clean as cleaned_check;
pub use checks::CHECKS_FILE;
pub use discard::FolderContents;
pub use filters::{Condition, MatchKind, SavedFilter, FILTERS_FILE};
pub use highlights::HIGHLIGHTS_FILE;
pub(crate) use identity::read_workspace_id;
pub use identity::{workspace_id_at, WORKSPACE_FILE};
pub use jobs::{secret_answer_values, secret_answers, without_secret_answers, SavedJob, JOBS_FILE};
pub use jumps::{JumpChainError, UnreadableWay};
pub use kind::{folder_kind, FolderKind};
pub use made_for::{MadeFor, NotItsWorkspace};
pub use moves::{HostMove, Moved};
use no_replace::rename_new;
pub(crate) use no_replace::rename_open_new;
pub use platforms::PLATFORMS_FILE;
pub use reach::Unavailable;
pub use roles::{Role, RoleIcon, RoleSource, NEUTRAL_ROLE_COLOR, ROLES_FILE};
pub use scripts::{ScriptError, SCRIPT_EXTENSION};
use search::SearchIndex;
pub use search::{FieldMatch, FilterView, SearchHit, SearchResults};
use settings::{
    apply_settings, folder_settings_read, settings_read, Level, AGENT_FORWARDING, ANSWER_LOGIN,
    ANTI_IDLE, ANTI_IDLE_SEND, AUTO_RECONNECT, BACKSPACE, BACKUP_ON_LOGIN, BREAK_SEQUENCE, BUTTONS,
    CONNECT_TIMEOUT, CREDENTIAL_PROFILE, DELETE_KEY, ENCODING, ENTER_ENABLE, ENTER_SENDS,
    ENVIRONMENT, FORWARDS, JUMP_HOST, KEEPALIVE, KEEPALIVE_MAX, LEGACY_CRYPTO, LOCAL_ECHO, LOGGING,
    LOG_ACTIONS, LOG_HEADER, LOG_KEEP_DAYS, LOG_MAX_SIZE, LOG_RAW, LOG_ROTATE_DAILY,
    LOG_TIMESTAMPS, LOG_TIME_ZONE, PASTE_LINE_DELAY, PASTE_WAIT_PROMPT, PLATFORM, PORT, PROTOCOL,
    PROXY, PROXY_COMMAND, PROXY_LOGIN, SERIAL, TELNET_TLS, TERMINAL_TYPE, TLS_CA_FILE,
    VERIFY_UPLOADS, WEB_LINKS, X11_FORWARDING,
};
pub use settings::{
    checked_forwards, BackspaceKey, DeleteKey, Effective, EffectiveSerial, EffectiveSettings,
    Encoding, EnterSends, Environment, FlowControl, ForwardSetting, Interval, LocalEcho,
    LogTimeZone, Origin, Parity, Protocol, SerialSettings, Settings, TerminalType, WebLink,
    X11Forwarding, DEFAULT_BAUD_RATE, DEFAULT_CONNECT_TIMEOUT_SECONDS, DEFAULT_DATA_BITS,
    DEFAULT_STOP_BITS, FORWARD_OFF, MAX_ANTI_IDLE_SEND_BYTES, MAX_BREAK_SEQUENCE_BYTES,
    MAX_CONNECT_TIMEOUT_SECONDS, MAX_INTERVAL_SECONDS, MAX_KEEPALIVE_MAX,
};
pub(crate) use snippets::{refuse_too_much, ReadySnippetSteps};
pub use snippets::{ExpandError, Snippet, SNIPPETS_FILE};
pub use watch::{Changes, CompareFiles, WatchError, WatchOptions, WorkspaceWatcher};
pub use web_links::{web_url, HostWebLink, WebLinkError};
use written::{plain, scalar_text};

/// The settings file a directory may hold: its description, tags and
/// inherited settings.
pub const FOLDER_SETTINGS_FILE: &str = "_folder.yaml";

/// Host file keys.
const NAME: &str = "name";
const ADDRESS: &str = "address";
const VENDOR: &str = "vendor";
const MODEL: &str = "model";
const SERIAL_NUMBER: &str = "serial_number";
const SITE: &str = "site";
const BUILDING: &str = "building";
const ROOM: &str = "room";
const RACK: &str = "rack";
const RACK_UNIT: &str = "rack_unit";
const ROLE: &str = "role";
const DESCRIPTION: &str = "description";
const TAGS: &str = "tags";
const CUSTOM: &str = "custom";

/// Where the app puts a built-in key that a host file does not have yet:
/// right after the nearest key before it in this list that the file has.
/// Keys the app does not know stay where they are.
pub const HOST_KEY_ORDER: [&str; 60] = [
    NAME,
    ADDRESS,
    PROTOCOL,
    PORT,
    CREDENTIAL_PROFILE,
    JUMP_HOST,
    PROXY,
    PROXY_LOGIN,
    PROXY_COMMAND,
    LEGACY_CRYPTO,
    AGENT_FORWARDING,
    X11_FORWARDING,
    ANSWER_LOGIN,
    ENTER_ENABLE,
    CONNECT_TIMEOUT,
    KEEPALIVE,
    KEEPALIVE_MAX,
    ANTI_IDLE,
    ANTI_IDLE_SEND,
    BREAK_SEQUENCE,
    LOGGING,
    VERIFY_UPLOADS,
    AUTO_RECONNECT,
    LOG_TIMESTAMPS,
    LOG_TIME_ZONE,
    LOG_HEADER,
    LOG_ROTATE_DAILY,
    LOG_MAX_SIZE,
    LOG_KEEP_DAYS,
    LOG_RAW,
    LOG_ACTIONS,
    BACKUP_ON_LOGIN,
    ENVIRONMENT,
    PASTE_LINE_DELAY,
    PASTE_WAIT_PROMPT,
    TERMINAL_TYPE,
    ENCODING,
    BACKSPACE,
    DELETE_KEY,
    ENTER_SENDS,
    LOCAL_ECHO,
    TELNET_TLS,
    TLS_CA_FILE,
    SERIAL,
    VENDOR,
    PLATFORM,
    MODEL,
    SERIAL_NUMBER,
    SITE,
    BUILDING,
    ROOM,
    RACK,
    RACK_UNIT,
    ROLE,
    DESCRIPTION,
    TAGS,
    WEB_LINKS,
    FORWARDS,
    BUTTONS,
    CUSTOM,
];

/// The same for a folder's settings file.
pub const FOLDER_KEY_ORDER: [&str; 48] = [
    DESCRIPTION,
    TAGS,
    PLATFORM,
    PROTOCOL,
    PORT,
    CREDENTIAL_PROFILE,
    JUMP_HOST,
    PROXY,
    PROXY_LOGIN,
    PROXY_COMMAND,
    LEGACY_CRYPTO,
    AGENT_FORWARDING,
    X11_FORWARDING,
    ANSWER_LOGIN,
    ENTER_ENABLE,
    CONNECT_TIMEOUT,
    KEEPALIVE,
    KEEPALIVE_MAX,
    ANTI_IDLE,
    ANTI_IDLE_SEND,
    BREAK_SEQUENCE,
    LOGGING,
    VERIFY_UPLOADS,
    AUTO_RECONNECT,
    LOG_TIMESTAMPS,
    LOG_TIME_ZONE,
    LOG_HEADER,
    LOG_ROTATE_DAILY,
    LOG_MAX_SIZE,
    LOG_KEEP_DAYS,
    LOG_RAW,
    LOG_ACTIONS,
    BACKUP_ON_LOGIN,
    ENVIRONMENT,
    PASTE_LINE_DELAY,
    PASTE_WAIT_PROMPT,
    TERMINAL_TYPE,
    ENCODING,
    BACKSPACE,
    DELETE_KEY,
    ENTER_SENDS,
    LOCAL_ECHO,
    TELNET_TLS,
    TLS_CA_FILE,
    SERIAL,
    WEB_LINKS,
    FORWARDS,
    BUTTONS,
];

/// The most files of a batch [`Workspace::agrees_with_disk`] reads: a save
/// writes one.
const AGREES_AT_MOST: usize = 16;

/// The extension of host files the app creates.
pub(crate) const HOST_EXTENSION: &str = "yaml";

/// A loaded workspace: its tree and the problems found while loading it.
#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
    /// See [`Workspace::id`].
    id: Option<String>,
    tree: Folder,
    /// The built-in roles, then the workspace's own.
    roles: Vec<Role>,
    /// The saved filters, in file order.
    filters: Vec<SavedFilter>,
    /// The workspace's highlight rules, then the built-in ones.
    highlights: Vec<ListedRule>,
    /// `highlights` compiled.
    highlighter: Highlighter,
    /// The built-in platform definitions, then the workspace's own; shared
    /// with each [`ResolvedHost`].
    platforms: Arc<Vec<ListedPlatform>>,
    /// The snippets, in file order.
    snippets: Vec<Snippet>,
    /// The snippets each platform pins to the button bar (#107).
    buttons: Vec<buttons::PlatformButtons>,
    /// The saved jobs, in file order.
    jobs: Vec<SavedJob>,
    /// The configuration checks, in file order.
    checks: Vec<CheckRule>,
    index: SearchIndex,
    /// Where each folder and host of `tree` is.
    places: Places,
    problems: Vec<Problem>,
    /// See [`Workspace::revision`].
    revision: u64,
    /// See [`Workspace::unavailable`].
    unavailable: Option<Unavailable>,
    /// Changes from outside were reported ([`Workspace::note_changes`])
    /// and not yet read: see [`Workspace::awaits_reload`].
    outside_pending: bool,
    /// See [`Workspace::set_unwatched`].
    unwatched: bool,
    /// See [`Workspace::set_recycle_bin`].
    recycle_bin: bool,
    /// See [`Workspace::letting_comments_go`].
    comments_let_go: Vec<LostComments>,
}

/// Where each folder and host sits in the tree, so that finding one by its
/// path does not walk its siblings: a folder of 20 000 hosts would make
/// every piece of work on all of them quadratic.
#[derive(Debug, Clone, Default)]
struct Places {
    /// A folder's path → the index of each folder on the way down to it.
    folders: HashMap<String, Vec<usize>>,
    /// A host → its index among its folder's hosts.
    hosts: HashMap<HostId, usize>,
    /// A host id as names are compared ([`names::folded`]) → the first host
    /// (in tree order: a folder's hosts, then its folders') whose id it is
    /// ignoring case and Unicode form.
    lower: HashMap<String, HostId>,
    /// A host's name as names are compared → the host that has it, `None`
    /// where several do.
    named: HashMap<String, Option<HostId>>,
}

impl Places {
    fn of(tree: &Folder) -> Self {
        fn walk(folder: &Folder, way: &mut Vec<usize>, places: &mut Places) {
            places.folders.insert(folder.path.clone(), way.clone());
            for (index, host) in folder.hosts.iter().enumerate() {
                places.hosts.insert(host.id.clone(), index);
                places
                    .lower
                    .entry(names::folded(host.id.as_str()))
                    .or_insert_with(|| host.id.clone());
                places
                    .named
                    .entry(names::folded(&host.name))
                    .and_modify(|only| *only = None)
                    .or_insert_with(|| Some(host.id.clone()));
            }
            for (index, child) in folder.folders.iter().enumerate() {
                way.push(index);
                walk(child, way, places);
                way.pop();
            }
        }
        let mut places = Self::default();
        walk(tree, &mut Vec::new(), &mut places);
        places
    }
}

/// A directory of the workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// The directory's name.
    pub name: String,
    /// The directory relative to the workspace root, `/`-separated; empty
    /// for the root.
    pub path: String,
    pub description: Option<String>,
    /// Tags every host below gets too.
    pub tags: Vec<String>,
    /// The settings this folder sets for everything below it.
    pub settings: Settings,
    /// Subfolders, ordered by name.
    pub folders: Vec<Folder>,
    /// Hosts in this directory, ordered by name.
    pub hosts: Vec<Host>,
}

impl Folder {
    /// The hosts in this folder and all folders below it.
    pub fn host_count(&self) -> usize {
        self.hosts.len() + self.folders.iter().map(Folder::host_count).sum::<usize>()
    }

    /// The ids of the hosts in this folder and all folders below it, in tree
    /// order: a folder's own hosts, then each subfolder's.
    pub fn host_ids(&self) -> Vec<HostId> {
        fn collect(folder: &Folder, ids: &mut Vec<HostId>) {
            ids.extend(folder.hosts.iter().map(|host| host.id.clone()));
            for child in &folder.folders {
                collect(child, ids);
            }
        }
        let mut ids = Vec::new();
        collect(self, &mut ids);
        ids
    }
}

/// Identifies a host within its workspace: the host file's path relative to
/// the workspace root, `/`-separated.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostId(String);

impl HostId {
    pub fn new(path: impl Into<String>) -> Self {
        Self(path.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The folder path and the file name.
    pub(crate) fn split(&self) -> (&str, &str) {
        self.0.rsplit_once('/').unwrap_or(("", &self.0))
    }

    /// The path of the folder the host is in, empty for the root.
    pub(crate) fn folder(&self) -> &str {
        self.split().0
    }

    /// The host file's name without its extension.
    pub(crate) fn stem(&self) -> &str {
        let (_, file) = self.split();
        file.rsplit_once('.').map_or(file, |(stem, _)| stem)
    }
}

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A host, read from its own file.
///
/// The text fields are `None` when the file does not set them. To change a
/// host, change a copy and pass it to [`Workspace::write_host`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub id: HostId,
    /// `name` in the file; the file name without its extension when absent.
    pub name: String,
    /// The management address (`address` in the file).
    pub address: String,
    pub vendor: Option<String>,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub site: Option<String>,
    pub building: Option<String>,
    pub room: Option<String>,
    pub rack: Option<String>,
    /// Text, as units are sometimes written `U12` or `12-13`; written as a
    /// number when it is one.
    pub rack_unit: Option<String>,
    /// The id of the host's role (`role` in the file), as written; see
    /// [`Workspace::host_role`] for the role it names.
    pub role: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    /// The user's own fields (`custom` in the file), in file order.
    pub custom: Vec<CustomField>,
    /// The settings the host sets itself (`port`, `platform` and the
    /// rest); see
    /// [`Workspace::resolve_host`] for what applies to it.
    #[serde(default)]
    pub settings: Settings,
    /// Everything the file holds, in file order, so that keys this version
    /// does not know survive a rewrite.
    #[serde(skip)]
    document: Mapping,
}

/// One of a host's own key/value fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomField {
    pub key: String,
    pub value: String,
}

impl CustomField {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }
}

impl Host {
    /// The optional built-in text fields with their file keys.
    fn text_fields(&self) -> [(&'static str, &Option<String>); 10] {
        [
            (VENDOR, &self.vendor),
            (MODEL, &self.model),
            (SERIAL_NUMBER, &self.serial_number),
            (SITE, &self.site),
            (BUILDING, &self.building),
            (ROOM, &self.room),
            (RACK, &self.rack),
            (RACK_UNIT, &self.rack_unit),
            (ROLE, &self.role),
            (DESCRIPTION, &self.description),
        ]
    }
}

/// A host with the settings that apply to it once inheritance is resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedHost {
    pub host: Host,
    pub settings: EffectiveSettings,
    /// The workspace's platform definitions: what is guarded on the host
    /// (#120) is worked out from them once it would type an anti-idle text
    /// (#340) or a break sequence (#136), not for every host resolved.
    #[serde(skip)]
    pub(crate) platforms: Arc<Vec<ListedPlatform>>,
}

impl ResolvedHost {
    /// The values snippets and web links fill their variables with (see
    /// [`crate::template`]): `name`, `address` and the other built-in fields
    /// by their file keys (`vendor`, `serial_number`, `rack_unit`, `role`
    /// (its id), ...), `platform` (the one that applies, perhaps a
    /// folder's), `tags` (inherited ones included, comma-separated),
    /// and each custom field as `custom.<key>` and, unless a built-in field
    /// has that name, `<key>`. Fields without a value (unset or blank) are
    /// left out, so that the user is asked for them.
    pub fn variables(&self) -> Variables {
        let host = &self.host;
        let mut values = Variables::new();
        let mut set = |name: &str, value: &str| {
            if !value.trim().is_empty() {
                values.set(name, value);
            }
        };
        set(NAME, &host.name);
        set(ADDRESS, &host.address);
        for (key, value) in host.text_fields() {
            set(key, value.as_deref().unwrap_or_default());
        }
        if let Some(platform) = &self.settings.platform {
            set(PLATFORM, &platform.value);
        }
        let tags: Vec<&str> = self
            .settings
            .tags
            .iter()
            .map(|tag| tag.value.as_str())
            .collect();
        set(TAGS, &tags.join(", "));
        let built_in = |key: &str| {
            [NAME, ADDRESS, PLATFORM, TAGS]
                .into_iter()
                .chain(host.text_fields().map(|(name, _)| name))
                .any(|name| name.eq_ignore_ascii_case(key))
        };
        for field in &host.custom {
            set(&format!("{CUSTOM}.{}", field.key), &field.value);
        }
        for field in host.custom.iter().filter(|field| !built_in(&field.key)) {
            set(&field.key, &field.value);
        }
        values
    }

    /// The SSH target for this host with a password login (as prompted
    /// for), on the resolved port, or SSH's default port when nothing sets
    /// one, with its legacy-crypto switch and connect timeout. The host alone: its jump hosts
    /// are left out (connect through [`crate::credentials::Profiles`],
    /// which adds them).
    pub fn ssh_target(&self, username: String, password: String) -> SshTarget {
        self.ssh_target_with(username, SshAuth::Password(password))
    }

    /// [`Self::ssh_target`] with any kind of login.
    pub fn ssh_target_with(&self, username: String, auth: SshAuth) -> SshTarget {
        SshTarget {
            host: self.host.address.clone(),
            port: self.port_or(DEFAULT_SSH_PORT),
            username,
            auth,
            jump_hosts: Vec::new(),
            legacy_crypto: self.settings.legacy_crypto.value,
            agent_forwarding: self.settings.agent_forwarding.value,
            x11_forwarding: X11Kind::of(self.settings.x11_forwarding.value),
            connect_timeout: self.connect_timeout(),
            keepalive: self.keepalive(),
            keepalive_max: self.settings.keepalive_max.value,
            anti_idle: self.anti_idle(),
            terminal_type: self.settings.terminal_type.value,
            proxy: self.proxy_route().as_ref().map(ProxyRoute::proxy),
        }
    }

    /// The proxy its first hop goes through (#127), as its `proxy` setting
    /// says, without a login (a named secret: connect through
    /// [`crate::credentials::Profiles`], which adds it). `None`: unset or
    /// `off`, connected directly, or through a proxy command
    /// ([`Self::proxy_route`]). The setting was checked when the workspace
    /// was read.
    pub fn proxy_address(&self) -> Option<ProxyAddress> {
        match ProxySetting::parse(&self.settings.proxy.as_ref()?.value) {
            Ok(ProxySetting::Through(address)) => Some(address),
            Ok(ProxySetting::Off) | Err(_) => None,
        }
    }

    /// The proxy command its first hop goes through (#127, part 2), as its
    /// `proxy_command` setting says; `None` when unset, or when a nearer
    /// `proxy` (`off` included) overrides it.
    pub fn proxy_command(&self) -> Option<ProxyCommandSpec> {
        ProxyCommandSpec::parse(&self.settings.proxy_command.as_ref()?.value).ok()
    }

    /// What its first hop goes through, as its settings say: a SOCKS5 or
    /// HTTP proxy, a proxy command, or nothing. Whichever of `proxy` and
    /// `proxy_command` is set nearest counts (one file never sets both).
    pub fn proxy_route(&self) -> Option<ProxyRoute> {
        self.proxy_address()
            .map(ProxyRoute::Server)
            .or_else(|| self.proxy_command().map(ProxyRoute::Command))
    }

    /// The port forwards its SSH sessions open (#21), as its settings
    /// resolve them (merged by name, nearest first; `off` ones dropped).
    /// Settings were checked when the workspace was read, so none fail.
    pub fn port_forwards(&self) -> Vec<crate::session::PortForward> {
        self.settings
            .forwards
            .iter()
            .filter_map(|forward| forward.value.port_forward()?.ok())
            .collect()
    }

    /// The telnet target for this host (also the endpoint of a raw one,
    /// #133): on the resolved port, or telnet's default when nothing sets
    /// one (992 over TLS), with its connect timeout and, if `telnet_tls`
    /// is on, TLS with the CA file as written. Its jump hosts are not
    /// looked at, nor a relative CA file resolved (connect through
    /// [`crate::credentials::Profiles::telnet_target`], which does both).
    pub fn telnet_target(&self) -> TelnetTarget {
        let tls = self.settings.telnet_tls.value.then(|| TelnetTls {
            ca_file: self
                .settings
                .tls_ca_file
                .as_ref()
                .map(|file| std::path::PathBuf::from(&file.value)),
        });
        TelnetTarget {
            host: self.host.address.clone(),
            port: self.telnet_port(),
            tls,
            connect_timeout: self.connect_timeout(),
            anti_idle: self.anti_idle(),
            jump_hosts: Vec::new(),
            terminal_type: self.settings.terminal_type.value,
            line: crate::session::LineOptions {
                enter_sends: self.settings.enter_sends.value,
                local_echo: self.settings.local_echo.value,
            },
            proxy: self.proxy_route().as_ref().map(ProxyRoute::proxy),
        }
    }

    /// The serial target for this host: its resolved serial port and line
    /// parameters; `None` if nothing sets a serial port for it.
    pub fn serial_target(&self) -> Option<SerialTarget> {
        let serial = &self.settings.serial;
        Some(SerialTarget {
            port: serial.port.as_ref()?.value.clone(),
            parameters: SerialParameters {
                baud_rate: serial.baud_rate.value,
                data_bits: serial.data_bits.value,
                parity: serial.parity.value,
                stop_bits: serial.stop_bits.value,
                flow_control: serial.flow_control.value,
            },
        })
    }

    /// The resolved port, or `default` (the protocol's) if nothing sets one.
    /// The port telnet reaches the host on: the one set, else telnet's
    /// default, 992 over TLS (#133).
    pub fn telnet_port(&self) -> u16 {
        self.port_or(if self.settings.telnet_tls.value {
            DEFAULT_TELNET_TLS_PORT
        } else {
            DEFAULT_TELNET_PORT
        })
    }

    pub(crate) fn port_or(&self, default: u16) -> u16 {
        self.settings
            .port
            .as_ref()
            .map_or(default, |port| port.value)
    }

    fn keepalive(&self) -> Keepalive {
        settings::as_sent(self.settings.keepalive.as_ref())
    }

    /// What the host's sessions send while open to keep the device from
    /// logging the user out (#111), if anything.
    fn anti_idle(&self) -> Option<AntiIdle> {
        let every = self.settings.anti_idle.value.duration()?;
        Some(AntiIdle {
            every,
            send: self
                .settings
                .anti_idle_send
                .as_ref()
                .map(|text| self.typed_text(&text.value, &self.typed_text_guard())),
        })
    }

    /// What Send break types in an SSH or raw TCP session to the host
    /// (#136), checked against its command guard, by itself and with the
    /// anti-idle text its sessions may type; `None` if nothing sets one.
    pub fn break_sequence(&self) -> Option<BreakSequence> {
        let text = self.settings.break_sequence.as_ref()?;
        let guard = self.typed_text_guard();
        let sequence = BreakSequence::from(self.typed_text(&text.value, &guard));
        let encoding = self.settings.encoding.value;
        // Without an interval no anti-idle text is typed.
        let idle = self.settings.anti_idle.value.duration();
        let idle = idle.and(self.settings.anti_idle_send.as_ref());
        Some(
            match idle.map(|text| self.typed_text(&text.value, &guard)) {
                // One that is never sent joins nothing.
                Some(idle) if idle.refusal(encoding).is_none() => sequence.beside(&idle, &guard),
                _ => sequence,
            },
        )
    }

    /// A text the workspace has typed into the host: whether the host is
    /// production, and whether the text runs a command of `guard`, the
    /// host's ([`Self::typed_text_guard`]).
    fn typed_text(&self, text: &str, guard: &CommandGuard) -> AntiIdleText {
        let production = self
            .settings
            .environment
            .as_ref()
            .is_some_and(|environment| environment.value == Environment::Production);
        AntiIdleText::new(text)
            .on_production(production)
            .guarded_by(guard)
    }

    /// The command guard such a text is checked against.
    fn typed_text_guard(&self) -> CommandGuard {
        let platform = self.settings.platform.as_ref();
        CommandGuard::for_platform(platform.map(|p| p.value.as_str()), &self.platforms)
    }

    fn connect_timeout(&self) -> Duration {
        Duration::from_secs(self.settings.connect_timeout.value.into())
    }

    /// What applies to pastes into this host's sessions, and the
    /// environment they are marked with.
    pub fn paste_safety(&self) -> PasteSafety {
        PasteSafety::of(&self.settings)
    }
}

/// A file that could not be loaded, or something in it that could not be
/// used, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// The file (or directory) relative to the workspace root, `/`-separated.
    pub file: String,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.file, self.message)
    }
}

/// The workspace folder itself could not be opened.
#[derive(Debug, thiserror::Error)]
#[error("cannot open workspace {}: {reason}", path.display())]
pub struct OpenError {
    pub path: PathBuf,
    pub reason: String,
}

/// An edit that was refused or failed. A refused edit changes no file.
#[derive(Debug, thiserror::Error)]
pub enum EditError {
    /// The folder or host is not in this workspace.
    #[error("{0} is not in this workspace")]
    NotFound(String),
    /// The workspace folder cannot be reached, or is now another workspace
    /// (see [`Workspace::unavailable`]): nothing is written.
    #[error("{0}, so nothing was saved")]
    Unavailable(Unavailable),
    /// The target folder already has an entry with this name (ignoring
    /// case and Unicode form, and for hosts the file extension).
    #[error("{0} already exists")]
    AlreadyExists(String),
    /// The name cannot be a file or folder name on every system.
    #[error("{}", invalid_name(.name, .reason))]
    InvalidName { name: String, reason: &'static str },
    /// The edit makes no sense (an empty address, a folder into itself, ...).
    #[error("{0}")]
    Invalid(String),
    /// The file was changed, broken or removed outside the app since the
    /// workspace was loaded: writing would undo that change, so nothing is
    /// written. Once the workspace is reloaded the edit can be made again.
    #[error("{file} {how} outside the app since it was loaded, so nothing was done to it; it shows as it is now once reloaded")]
    ChangedOutside { file: String, how: &'static str },
    /// The entry of a workspace-wide file, or the description of a folder, is
    /// no longer as the user who saves or deletes it was shown it (#521,
    /// #596): someone else changed or removed it in the file, and that is not
    /// undone. `now` is what the file holds, `None` if it is gone. Shown that,
    /// the user can make the edit again.
    #[error("the {what} {how} outside the app since it was shown here, so nothing was written", how = if .now.is_some() { "was changed" } else { "was removed" })]
    ChangedSinceShown {
        what: String,
        now: Option<Box<EntryNow>>,
    },
    /// Deleting the folder would delete the files in it, and that was not
    /// confirmed.
    #[error("{folder} holds {contents}")]
    FolderNotEmpty {
        folder: String,
        contents: FolderContents,
    },
    /// The save would remove comments from these files, and nobody said that
    /// they may go ([`Workspace::letting_comments_go`]): nothing is written.
    #[error("{}", loses_comments(.0))]
    LosesComments(Vec<LostComments>),
    /// The file system refused.
    #[error("cannot write {file}: {source}")]
    Io {
        file: String,
        #[source]
        source: io::Error,
    },
}

/// An entry of a workspace-wide file, or a folder's description, as the file
/// holds it now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
// Its size does not matter: an error holds it in a box.
#[allow(clippy::large_enum_variant)]
pub enum EntryNow {
    Snippet(Snippet),
    HighlightRule(HighlightRule),
    Platform(PlatformDefinition),
    Filter(SavedFilter),
    Job(SavedJob),
    Check(CheckRule),
    Description(String),
}

/// Refuses to save over or delete an entry that is not `shown` any more, the version
/// the user was shown (#521). `now`: the entry as the file has it, `Err` if
/// it has one that cannot be read, which nobody can be shown.
fn still_as_shown<T: PartialEq>(
    what: String,
    shown: &T,
    now: Result<Option<T>, ()>,
    entry: impl FnOnce(T) -> EntryNow,
) -> Result<(), EditError> {
    match now {
        Ok(Some(now)) if now == *shown => Ok(()),
        Ok(now) => Err(EditError::ChangedSinceShown {
            what,
            now: now.map(|now| Box::new(entry(now))),
        }),
        Err(()) => Err(EditError::Invalid(format!(
            "the {what} was changed outside the app and cannot be read any more, so nothing was written: correct it in the file first"
        ))),
    }
}

/// [`still_as_shown`] for the snippet `shown` in the snippets file's
/// `document`.
fn snippet_as_shown(document: &Mapping, shown: &Snippet) -> Result<(), EditError> {
    still_as_shown(
        format!("snippet {}", shown.name.trim()),
        shown,
        snippets::find(document, &shown.name),
        EntryNow::Snippet,
    )
}

/// [`still_as_shown`] for a saved filter.
fn filter_as_shown(document: &Mapping, shown: &SavedFilter) -> Result<(), EditError> {
    still_as_shown(
        format!("filter {}", shown.name.trim()),
        shown,
        filters::find(document, &shown.name),
        EntryNow::Filter,
    )
}

/// [`still_as_shown`] for a saved job.
fn job_as_shown(document: &Mapping, shown: &SavedJob) -> Result<(), EditError> {
    still_as_shown(
        format!("saved job {}", shown.name.trim()),
        shown,
        jobs::find(document, &shown.name),
        EntryNow::Job,
    )
}

/// [`still_as_shown`] for a configuration check.
fn check_as_shown(document: &Mapping, shown: &CheckRule) -> Result<(), EditError> {
    still_as_shown(
        format!("check {}", shown.name.trim()),
        shown,
        checks::find(document, &shown.name),
        EntryNow::Check,
    )
}

/// [`still_as_shown`] for a highlight rule; `rules` are those of `document`.
fn rule_as_shown(
    document: &Mapping,
    rules: &[ListedRule],
    shown: &HighlightRule,
) -> Result<(), EditError> {
    still_as_shown(
        format!("highlight rule {}", shown.name.trim()),
        shown,
        highlights::find(document, rules, &shown.name).map(|now| now.map(|now| now.rule.clone())),
        EntryNow::HighlightRule,
    )
}

/// [`still_as_shown`] for a platform; `listed` are those of `document`.
fn platform_as_shown(
    document: &Mapping,
    listed: &[ListedPlatform],
    shown: &PlatformDefinition,
) -> Result<(), EditError> {
    still_as_shown(
        format!("platform {}", shown.name.trim()),
        shown,
        platforms::find(document, listed, &shown.name)
            .map(|now| now.map(|now| now.definition.clone())),
        EntryNow::Platform,
    )
}

/// Whether the window is told the same of both. A host and a folder hold more
/// that never leaves the core (a host's whole file, the forwards that cannot
/// be used).
fn told_alike<T: Serialize>(a: &T, b: &T) -> bool {
    match (serde_json::to_value(a), serde_json::to_value(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The folder at `path` in a message.
fn folder_named(path: &str) -> &str {
    if path.is_empty() {
        "the workspace folder"
    } else {
        path
    }
}

/// The comments a save would remove from a file (#533).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LostComments {
    /// The file, from the workspace's root.
    pub file: String,
    /// Each from its `#` on, in the order of the file.
    pub comments: Vec<String>,
}

fn loses_comments(lost: &[LostComments]) -> String {
    let what = match lost {
        [LostComments { file, comments }] => match comments.as_slice() {
            [comment] => format!("the comment \"{comment}\" from {file}"),
            comments => format!("{} comments from {file}", comments.len()),
        },
        files => format!("comments from {} files", files.len()),
    };
    format!("this would remove {what}, so nothing was saved")
}

/// An empty name is said plainly, not quoted as `""` (#116).
fn invalid_name(name: &str, reason: &str) -> String {
    if name.is_empty() {
        "the name is empty".into()
    } else if name.chars().count() > 60 {
        // A name too long to be one is not shown whole.
        let start: String = name.chars().take(40).collect();
        format!("\"{start}…\" cannot be used as a name: {reason}")
    } else {
        format!("\"{name}\" cannot be used as a name: {reason}")
    }
}

/// What [`Workspace::save_platform_over`] did.
pub(crate) struct PlatformSave {
    /// The definition as saved: names trimmed, blank values dropped.
    pub(crate) saved: PlatformDefinition,
    /// What it took the place of, none for a new one; `None` for an entry
    /// that could not be read as a definition.
    pub(crate) replaced: Vec<Option<ListedPlatform>>,
}

/// Whether deleting a folder may delete the files inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderDeletion {
    /// Refuse with [`EditError::FolderNotEmpty`] if it holds any file but
    /// folder settings (and the empty `.gitkeep` that keeps a folder in git).
    IfEmpty,
    /// The user confirmed: delete it with everything in it, which is what
    /// [`EditError::FolderNotEmpty`] told them. Refused with that again if it
    /// holds something else by now.
    WithContents(FolderContents),
}

/// Refuses a workspace root that is not there, is a file or cannot be
/// listed, in the user's words (#116).
fn check_root(root: &Path) -> Result<(), OpenError> {
    let open_error = |reason: String| OpenError {
        path: root.to_path_buf(),
        reason,
    };
    let metadata = fs::metadata(root).map_err(|error| {
        open_error(if error.kind() == io::ErrorKind::NotFound {
            "there is no such folder; check the path, or create a new workspace there".into()
        } else {
            error.to_string()
        })
    })?;
    if !metadata.is_dir() {
        return Err(open_error(
            "it is a file, not a folder; choose the folder that holds the host files".into(),
        ));
    }
    fs::read_dir(root).map_err(|error| open_error(error.to_string()))?;
    Ok(())
}

/// Leave of the policy to open the workspace at `root`.
fn may_open(root: &Path) -> Result<OpenWorkspace, OpenError> {
    policy::in_force()
        .open_workspace(root)
        .map_err(|reason| OpenError {
            path: root.to_path_buf(),
            reason,
        })
}

/// The folder of a workspace that was opened ([`Workspace::opened_root`]).
#[derive(Debug, Clone)]
pub struct OpenedRoot(PathBuf);

impl OpenedRoot {
    fn new(root: PathBuf, _allowed: OpenWorkspace) -> Self {
        Self(root)
    }
}

impl Workspace {
    /// Loads the workspace folder at `root`. Only a missing or unreadable
    /// root fails; bad files inside it are reported by [`Self::problems`].
    ///
    /// Refused where the policy (#176) says that workspaces are opened from
    /// other folders.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, OpenError> {
        let root = root.as_ref().to_path_buf();
        check_root(&root)?;
        let allowed = may_open(&root)?;
        Ok(Self::load(OpenedRoot::new(root, allowed)))
    }

    /// The folder this workspace was opened from, to load it again from
    /// there without holding it.
    pub fn opened_root(&self) -> OpenedRoot {
        OpenedRoot(self.root.clone())
    }

    /// [`Self::open`] for a workspace that is open: a policy that came since
    /// does not take it away, as work in it could not be finished.
    pub fn load_again(root: OpenedRoot) -> Result<Self, OpenError> {
        check_root(&root.0)?;
        Ok(Self::load(root))
    }

    fn load(OpenedRoot(root): OpenedRoot) -> Self {
        let name = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string());
        let mut problems = Vec::new();
        let id = identity::load_id(&root, &mut problems);
        let tree = load_folder(&root, name, String::new(), &mut problems);
        problems.extend(shared_ids(&tree));
        let roles = load_file(
            &root,
            ROLES_FILE,
            &mut problems,
            roles::built_in,
            roles::with_workspace_roles,
        );
        let filters = load_file(&root, FILTERS_FILE, &mut problems, Vec::new, filters::load);
        let highlights = load_file(
            &root,
            HIGHLIGHTS_FILE,
            &mut problems,
            crate::highlight::built_in_rules,
            highlights::load,
        );
        let highlighter = compile_highlights(&highlights);
        let platforms = Arc::new(load_file(
            &root,
            PLATFORMS_FILE,
            &mut problems,
            crate::platform::built_in_platforms,
            platforms::load,
        ));
        let snippets = load_file(
            &root,
            SNIPPETS_FILE,
            &mut problems,
            Vec::new,
            snippets::load,
        );
        let buttons = load_file(&root, BUTTONS_FILE, &mut problems, Vec::new, buttons::load);
        let jobs = load_file(&root, JOBS_FILE, &mut problems, Vec::new, jobs::load);
        let checks = load_file(&root, CHECKS_FILE, &mut problems, Vec::new, checks::load);
        let index = SearchIndex::build(&tree, |id| roles::find(&roles, id).map(|r| r.name.clone()));
        let places = Places::of(&tree);
        problems.sort_by(|a, b| a.file.cmp(&b.file));
        Self {
            root,
            id,
            tree,
            roles,
            filters,
            highlights,
            highlighter,
            platforms,
            snippets,
            buttons,
            jobs,
            checks,
            index,
            places,
            problems,
            revision: 0,
            unavailable: None,
            outside_pending: false,
            unwatched: false,
            recycle_bin: false,
            comments_let_go: Vec::new(),
        }
    }

    /// Counts the reloads since the workspace was opened: every edit that
    /// wrote files and every [`Self::refresh`] that found a change. Of two
    /// views of the same workspace, the one with the higher revision is
    /// newer.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The folder this workspace was opened from.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folders whoever writes this workspace may write to: its own,
    /// and the log folder it suggests, unless that is one never used (no full
    /// path, or one that a link leads to a network share). One written as a
    /// share is listed, and nothing may look at it. A proxy command's program
    /// is refused there (#127).
    pub(crate) fn folders_it_controls(&self) -> Vec<PathBuf> {
        let mut folders = vec![self.root.clone()];
        if let Some(log_folder) = self.suggested_log_folder() {
            // One written as a share counts by its text: even a look for links
            // would reach its server.
            let by_text = crate::session::is_network_path(&log_folder)
                || crate::session::device_name(&log_folder).is_some();
            let folder = PathBuf::from(log_folder);
            if folder.is_absolute()
                && (by_text || plain_file::refuse_shares_on_the_way(&folder).is_ok())
            {
                folders.push(folder);
            }
        }
        folders
    }

    /// What a credential store keeps this workspace's profiles under: its
    /// identifier ([`Self::id`]), so that they follow the workspace when its
    /// folder moves; until it has one, the folder's full path
    /// ([`Self::path_credential_scope`]).
    pub fn credential_scope(&self) -> String {
        match &self.id {
            Some(id) => id.clone(),
            None => self.path_credential_scope(),
        }
    }

    /// The root folder of the tree.
    pub fn tree(&self) -> &Folder {
        &self.tree
    }

    /// The roles hosts can have: the built-in ones, then the workspace's
    /// own (one with a built-in id replaces it in place).
    pub fn roles(&self) -> &[Role] {
        &self.roles
    }

    /// The role with this id (ignoring case), if the workspace has it.
    pub fn role(&self, id: &str) -> Option<&Role> {
        roles::find(&self.roles, id)
    }

    /// The role the host `id` names, if it has one: the workspace's role of
    /// that id, else a neutral one ([`RoleSource::Undefined`]), so a host
    /// with a role the workspace does not define still shows.
    pub fn host_role(&self, id: &HostId) -> Option<Role> {
        self.role_shown(self.host(id)?)
    }

    /// [`Self::host_role`] for every host that has a role, by host id.
    pub fn host_roles(&self) -> BTreeMap<HostId, Role> {
        fn walk(workspace: &Workspace, folder: &Folder, roles: &mut BTreeMap<HostId, Role>) {
            for host in &folder.hosts {
                if let Some(role) = workspace.role_shown(host) {
                    roles.insert(host.id.clone(), role);
                }
            }
            for child in &folder.folders {
                walk(workspace, child, roles);
            }
        }
        let mut roles = BTreeMap::new();
        walk(self, &self.tree, &mut roles);
        roles
    }

    /// The ids of the hosts whose resolved `auto_reconnect` is on.
    pub fn hosts_reconnecting_by_themselves(&self) -> std::collections::BTreeSet<HostId> {
        let mut found = std::collections::BTreeSet::new();
        self.each_resolved(|id, settings| {
            if settings.auto_reconnect.value {
                found.insert(id.clone());
            }
        });
        found
    }

    /// [`ResolvedHost::paste_safety`] for every host, by host id: its
    /// environment (for its sessions' colours) and paste line delay.
    pub fn host_paste_safety(&self) -> BTreeMap<HostId, PasteSafety> {
        let mut found = BTreeMap::new();
        self.each_resolved(|id, settings| {
            found.insert(id.clone(), PasteSafety::of(settings));
        });
        found
    }

    /// Gives `take` every host's id with the settings that apply to it, in
    /// tree order.
    fn each_resolved(&self, mut take: impl FnMut(&HostId, &EffectiveSettings)) {
        fn walk<'a>(
            folder: &'a Folder,
            levels: &mut Vec<Level<'a>>,
            take: &mut dyn FnMut(&HostId, &EffectiveSettings),
        ) {
            levels.push(Level::of(folder));
            for host in &folder.hosts {
                levels.push(Level::of_host(host));
                take(&host.id, &settings::resolve(levels));
                levels.pop();
            }
            for child in &folder.folders {
                walk(child, levels, take);
            }
            levels.pop();
        }
        walk(&self.tree, &mut Vec::new(), &mut take);
    }

    fn role_shown(&self, host: &Host) -> Option<Role> {
        let role = host.role.as_deref()?;
        Some(
            self.role(role)
                .cloned()
                .unwrap_or_else(|| Role::undefined(role)),
        )
    }

    /// The hosts matching every word of `query`, best first, at most
    /// `limit` of them (see the search index's rules in `search.rs`). An
    /// empty query lists every host by name.
    pub fn search(&self, query: &str, limit: usize) -> SearchResults {
        self.index.search(query, limit)
    }

    /// The saved filters, in the order of the filters file.
    pub fn filters(&self) -> &[SavedFilter] {
        &self.filters
    }

    /// The saved filter called `name` (ignoring case and surrounding
    /// blanks).
    pub fn filter(&self, name: &str) -> Option<&SavedFilter> {
        let name = names::folded(name.trim());
        self.filters
            .iter()
            .find(|filter| names::folded(filter.name.trim()) == name)
    }

    /// The hosts `filter` matches and the folders holding them, or why one of
    /// its conditions is not valid (a filter made by hand, never saved).
    pub fn apply_filter(&self, filter: &SavedFilter) -> Result<FilterView, String> {
        self.index.apply(filter)
    }

    /// Saves `filter` to the filters file, in place of `shown`, the filter as
    /// the user was shown it, or as a new one after the others when `shown` is
    /// `None`. Names and values are trimmed; a filter without a name, without
    /// conditions, with a blank value, an unknown field or a field other than
    /// `tag` given twice is refused, and so is one with the name of another,
    /// one that is not as shown in the file any more, or a new one with the
    /// name of one in the file ([`EditError::ChangedSinceShown`]).
    pub fn save_filter(
        &mut self,
        shown: Option<&SavedFilter>,
        filter: &SavedFilter,
    ) -> Result<(), EditError> {
        let filter = filters::clean(filter).map_err(EditError::Invalid)?;
        self.edit_file(FILTERS_FILE.into(), |document| {
            match shown {
                Some(shown) => filter_as_shown(document, shown)?,
                // One the user has not seen has the name.
                None => {
                    if let Ok(Some(now)) = filters::find(document, &filter.name) {
                        return Err(EditError::ChangedSinceShown {
                            what: format!("filter {}", now.name),
                            now: Some(Box::new(EntryNow::Filter(now))),
                        });
                    }
                }
            }
            let previous = shown.map(|shown| shown.name.as_str());
            filters::write(document, previous, &filter)
                .map_err(|name| EditError::AlreadyExists(format!("filter {name}")))
        })
    }

    /// Deletes the filter `shown` from the filters file, unless it is not as
    /// shown there any more ([`EditError::ChangedSinceShown`]); the file goes
    /// when no filter is left.
    pub fn delete_filter(&mut self, shown: &SavedFilter) -> Result<(), EditError> {
        self.edit_file(FILTERS_FILE.into(), |document| {
            filter_as_shown(document, shown)?;
            entries::remove(document, &shown.name);
            Ok(())
        })
    }

    /// The highlight rules: the workspace's own (file order), then the
    /// built-in ones (as the workspace changes them). Rules whose pattern
    /// cannot be used are listed with why; they highlight nothing.
    pub fn highlight_rules(&self) -> &[ListedRule] {
        &self.highlights
    }

    /// The highlight rules that apply, compiled: those turned on whose
    /// pattern can be used.
    pub fn highlighter(&self) -> &Highlighter {
        &self.highlighter
    }

    /// Saves `rule` to the highlights file, in place of `shown`, the rule as
    /// the user was shown it, or as a new rule after the others when `shown`
    /// is `None`. A built-in rule keeps its name, and only what differs from
    /// the built-in one is written. A rule without a name, an unknown colour,
    /// a name another rule has, a new rule with a built-in name, or a rule
    /// turned on whose pattern cannot be used is refused (a rule with a broken
    /// pattern can be turned off). So is one that is not as shown in the file
    /// any more ([`EditError::ChangedSinceShown`]).
    pub fn save_highlight_rule(
        &mut self,
        shown: Option<&HighlightRule>,
        rule: &HighlightRule,
    ) -> Result<(), EditError> {
        let rule = highlights::clean(rule).map_err(EditError::Invalid)?;
        self.edit_file(HIGHLIGHTS_FILE.into(), |document| {
            // Judged by the file as it is, not as it was loaded: someone else
            // may have written it since.
            let (rules, _) = highlights::load(document);
            let mut previous = rule.name.clone();
            if let Some(shown) = shown {
                rule_as_shown(document, &rules, shown)?;
                previous = shown.name.clone();
                if crate::highlight::built_in(&previous).is_some()
                    && !highlights::same(&previous, &rule.name)
                {
                    return Err(EditError::Invalid(format!(
                        "the built-in highlight rule {previous} cannot be renamed"
                    )));
                }
            }
            let renamed = !highlights::same(&previous, &rule.name);
            if (shown.is_none() || renamed) && highlights::taken(document, &rules, &rule.name) {
                return Err(EditError::AlreadyExists(format!(
                    "highlight rule {}",
                    rule.name
                )));
            }
            highlights::write(document, &previous, &rule);
            Ok(())
        })
    }

    /// Deletes the workspace's highlight rule `shown`, or for a built-in rule
    /// the workspace changes, its changes. A built-in rule as built in cannot
    /// be deleted (it can be turned off), nor one that is not as shown in the
    /// file any more ([`EditError::ChangedSinceShown`]).
    pub fn delete_highlight_rule(&mut self, shown: &HighlightRule) -> Result<(), EditError> {
        self.edit_file(HIGHLIGHTS_FILE.into(), |document| {
            let (rules, _) = highlights::load(document);
            rule_as_shown(document, &rules, shown)?;
            if !entries::remove(document, &shown.name) {
                return Err(EditError::Invalid(format!(
                    "the highlight rule {} is built in: turn it off instead",
                    shown.name.trim()
                )));
            }
            Ok(())
        })
    }

    /// The platform definitions: the built-in ones (as the workspace changes
    /// them), then the workspace's own (file order). Definitions with a
    /// pattern that cannot be used are listed with why; they are not used.
    pub fn platforms(&self) -> &[ListedPlatform] {
        &self.platforms
    }

    /// The definition a platform setting of `text` names: by name, else by
    /// other name, ignoring case (and surrounding blanks). `None` when no
    /// definition answers to it, or the one that does cannot be used.
    pub fn platform(&self, text: &str) -> Option<&PlatformDefinition> {
        crate::platform::find(&self.platforms, text)
    }

    /// The definition the platform that applies to host `id` (its own or
    /// inherited) names, if any (see [`Self::platform`]).
    pub fn host_platform(&self, id: &HostId) -> Option<&PlatformDefinition> {
        Some(&self.host_platform_listed(id)?.definition)
    }

    /// The same definition as [`Self::host_platform`], with where it comes
    /// from: what decides whether it needs the user's approval before
    /// anything is sent with it out of sight (`crate::approvals`).
    pub fn host_platform_listed(&self, id: &HostId) -> Option<&ListedPlatform> {
        let resolved = self.resolve_host(id)?;
        let found =
            crate::platform::find_listed(&self.platforms, &resolved.settings.platform?.value)?;
        found.error.is_none().then_some(found)
    }

    /// What the command guard asks about on host `id` (#120): every host's
    /// commands, its built-in platform's as shipped, and what its
    /// definition adds (`crate::guard::CommandGuard::for_platform`). A
    /// host not in the workspace gets every host's.
    pub fn command_guard(&self, id: &HostId) -> crate::guard::CommandGuard {
        let platform = self
            .resolve_host(id)
            .and_then(|resolved| resolved.settings.platform)
            .map(|platform| platform.value);
        crate::guard::CommandGuard::for_platform(platform.as_deref(), &self.platforms)
    }

    /// How an upload to host `id` is checked on the device (#166): its
    /// platform's checksum command, unless the host's `verify_uploads` is
    /// off, or unavailable with why (no platform, no command, a
    /// definition from the workspace not approved in `approvals`).
    pub fn upload_check(
        &self,
        id: &HostId,
        approvals: &crate::approvals::Approvals,
    ) -> crate::files::UploadCheck {
        let Some(resolved) = self.resolve_host(id) else {
            return crate::files::UploadCheck::Off;
        };
        let listed = self.host_platform_listed(id);
        let check = crate::files::UploadCheck::of(
            listed.map(|listed| &listed.definition),
            resolved.settings.verify_uploads.value,
        );
        approvals.gate_check(check, listed)
    }

    /// Where files belong on host `id`: the file folder of the definition
    /// its effective platform names ([`Self::host_platform`]); `None`
    /// without a platform, a usable definition or the value.
    pub fn host_file_folder(&self, id: &HostId) -> Option<&str> {
        self.host_platform(id)?.file_folder.as_deref()
    }

    /// Every name and other name of a definition, trimmed and in lower
    /// case, with the definition it finds (as [`Self::platform`] does, but
    /// also one that cannot be used), for the interface.
    pub fn platform_names(&self) -> BTreeMap<String, PlatformName> {
        let names = self.platforms.iter().map(|l| (&l.definition.name, l));
        let others = self
            .platforms
            .iter()
            .flat_map(|l| l.definition.other_names.iter().map(move |name| (name, l)));
        // The first that has a name is the one it finds, names before others.
        let mut found = HashMap::new();
        names
            .chain(others)
            .map(|(text, listed)| {
                let listed = *found.entry(names::trimmed_key(text)).or_insert(listed);
                let name = PlatformName {
                    definition: listed.definition.name.clone(),
                    usable: listed.error.is_none(),
                };
                (text.trim().to_lowercase(), name)
            })
            .collect()
    }

    /// Saves `definition` to the platforms file, in place of `shown`, the
    /// definition as the user was shown it, or as a new one after the others
    /// when `shown` is `None`. A built-in definition keeps its name, and
    /// only what differs from the built-in one is written (nothing, when
    /// nothing does). Refused: no name or prompt, a pattern that cannot be
    /// used, a name or other name another definition has, a new definition
    /// with a built-in name, one that is not as shown in the file any more
    /// ([`EditError::ChangedSinceShown`]).
    pub fn save_platform(
        &mut self,
        shown: Option<&PlatformDefinition>,
        definition: &PlatformDefinition,
    ) -> Result<(), EditError> {
        self.save_platform_over(shown, definition).map(|_| ())
    }

    /// [`Self::save_platform`], saying what was saved and what it took the
    /// place of. That is read from the very document the save changes, not
    /// from what this value had loaded: someone else may have written the
    /// file since (#212).
    pub(crate) fn save_platform_over(
        &mut self,
        shown: Option<&PlatformDefinition>,
        definition: &PlatformDefinition,
    ) -> Result<PlatformSave, EditError> {
        let definition = platforms::clean(definition).map_err(EditError::Invalid)?;
        let mut replaced = Vec::new();
        self.edit_file(PLATFORMS_FILE.into(), |document| {
            let (listed, _) = platforms::load(document);
            let mut previous = definition.name.clone();
            if let Some(shown) = shown {
                platform_as_shown(document, &listed, shown)?;
                previous = shown.name.clone();
                if crate::platform::built_in_platform(&previous).is_some()
                    && !definition.is_named(&previous)
                {
                    return Err(EditError::Invalid(format!(
                        "the built-in platform {previous} cannot be renamed"
                    )));
                }
            }
            let others = listed.iter().filter(|listed| {
                shown.is_none_or(|shown| !listed.definition.is_named(&shown.name))
            });
            for other in others {
                let taken = std::iter::once(&definition.name)
                    .chain(&definition.other_names)
                    .find(|name| {
                        other.definition.is_named(name) || other.definition.answers_to(name)
                    });
                if let Some(name) = taken {
                    return Err(EditError::AlreadyExists(format!(
                        "the name {name} (platform {})",
                        other.definition.name
                    )));
                }
            }
            // One that cannot be read is not listed, and not written over.
            let new_name = shown.is_none() || !definition.is_named(&previous);
            if new_name && entries::has(document, &definition.name) {
                return Err(EditError::AlreadyExists(format!(
                    "platform {}",
                    definition.name
                )));
            }
            replaced = platforms::replaced(document, &previous, &definition.name);
            if replaced.is_empty() && shown.is_some() {
                // Not in the file: built in and unchanged.
                let built_in = listed
                    .into_iter()
                    .find(|listed| listed.definition.is_named(&previous));
                replaced.extend(built_in.map(Some));
            }
            platforms::write(document, &previous, &definition);
            Ok(())
        })?;
        Ok(PlatformSave {
            saved: definition,
            replaced,
        })
    }

    /// Deletes the workspace's platform definition `shown`, or for a built-in
    /// definition the workspace changes, its changes (a reset). A built-in
    /// definition as built in cannot be deleted, nor one that is not as shown
    /// in the file any more ([`EditError::ChangedSinceShown`]).
    pub fn delete_platform(&mut self, shown: &PlatformDefinition) -> Result<(), EditError> {
        self.edit_file(PLATFORMS_FILE.into(), |document| {
            let (listed, _) = platforms::load(document);
            platform_as_shown(document, &listed, shown)?;
            if !entries::remove(document, &shown.name) {
                return Err(EditError::Invalid(format!(
                    "the platform {} is built in and unchanged",
                    shown.name.trim()
                )));
            }
            Ok(())
        })
    }

    /// The snippets, in the order of the snippets file.
    pub fn snippets(&self) -> &[Snippet] {
        &self.snippets
    }

    /// The snippet called `name` (ignoring case).
    pub fn snippet(&self, name: &str) -> Option<&Snippet> {
        self.snippets
            .iter()
            .find(|snippet| snippets::same(&snippet.name, name))
    }

    /// The snippets having every word of `query` in their name, group or
    /// text (ignoring case): those with all of them in the name first, each
    /// part in file order. An empty query gives them all.
    pub fn find_snippets(&self, query: &str) -> Vec<&Snippet> {
        let words: Vec<String> = query.split_whitespace().map(names::folded).collect();
        let mut found: Vec<(bool, &Snippet)> = self
            .snippets
            .iter()
            .filter_map(|snippet| snippet.matches(&words).map(|by_name| (by_name, snippet)))
            .collect();
        found.sort_by_key(|(by_name, _)| !by_name);
        found.into_iter().map(|(_, snippet)| snippet).collect()
    }

    /// Saves `snippet` to the snippets file, in place of `shown`, the snippet
    /// as the user was shown it, or as a new one after the others when `shown`
    /// is `None`. Returns it as the file holds it: its name and group are
    /// trimmed (a blank group is none). A snippet without a name or text, or
    /// with the name of another snippet, is refused, and so is one that is
    /// not as shown in the file any more ([`EditError::ChangedSinceShown`]).
    pub fn save_snippet(
        &mut self,
        shown: Option<&Snippet>,
        snippet: &Snippet,
    ) -> Result<Snippet, EditError> {
        let snippet = snippets::clean(snippet).map_err(|message| {
            EditError::Invalid(format!("the snippet cannot be saved: {message}"))
        })?;
        let mut saved = None;
        self.edit_file(SNIPPETS_FILE.into(), |document| {
            if let Some(shown) = shown {
                snippet_as_shown(document, shown)?;
            }
            let previous = shown.map(|shown| shown.name.as_str());
            snippets::write(document, previous, &snippet)
                .map_err(|name| EditError::AlreadyExists(format!("snippet {name}")))?;
            saved = snippets::find(document, &snippet.name).ok().flatten();
            Ok(())
        })?;
        Ok(saved.unwrap_or(snippet))
    }

    /// Deletes the snippet `shown`, unless it is not as shown in the file any
    /// more ([`EditError::ChangedSinceShown`]); the file goes when no snippet
    /// is left.
    pub fn delete_snippet(&mut self, shown: &Snippet) -> Result<(), EditError> {
        self.edit_file(SNIPPETS_FILE.into(), |document| {
            snippet_as_shown(document, shown)?;
            entries::remove(document, &shown.name);
            Ok(())
        })
    }

    /// The saved jobs, in the order of the jobs file.
    pub fn saved_jobs(&self) -> &[SavedJob] {
        &self.jobs
    }

    /// The saved job called `name` (ignoring case).
    pub fn saved_job(&self, name: &str) -> Option<&SavedJob> {
        self.jobs.iter().find(|job| jobs::same(&job.name, name))
    }

    /// Saves `job` to the jobs file, in place of `shown`, the saved job as the
    /// user was shown it (a rename keeps its place), or as a new one after the
    /// others when `shown` is `None`. Names, the snippet name, the script path
    /// and the target are trimmed. A job without a name, with the name of
    /// another, a config backup, or a list of hosts (rather than a folder, a
    /// saved filter or one host) is refused, and so is one that is not as
    /// shown in the file any more ([`EditError::ChangedSinceShown`]). What it
    /// names need not exist (see [`crate::job::saved_job_problem`]), but a
    /// file or folder of this computer must be named by its whole path.
    /// Where a user saves one, [`crate::approvals::Approvals::save_job`]
    /// approves it too.
    pub fn save_job(&mut self, shown: Option<&SavedJob>, job: &SavedJob) -> Result<(), EditError> {
        let job = jobs::clean(job)
            .and_then(|job| crate::job::whole_path(&job.step).map(|()| job))
            .map_err(|message| EditError::Invalid(format!("the job cannot be saved: {message}")))?;
        self.edit_file(JOBS_FILE.into(), |document| {
            if let Some(shown) = shown {
                job_as_shown(document, shown)?;
            }
            let previous = shown.map(|shown| shown.name.as_str());
            jobs::write(document, previous, &job)
                .map_err(|name| EditError::AlreadyExists(format!("saved job {name}")))
        })
    }

    /// `job` as [`Self::save_job`] writes it; `None` for one it refuses.
    pub(crate) fn job_as_saved(job: &SavedJob) -> Option<SavedJob> {
        jobs::clean(job).ok()
    }

    /// Deletes the saved job `shown`, unless it is not as shown in the file
    /// any more ([`EditError::ChangedSinceShown`]); the file goes when no
    /// saved job is left.
    pub fn delete_job(&mut self, shown: &SavedJob) -> Result<(), EditError> {
        self.edit_file(JOBS_FILE.into(), |document| {
            job_as_shown(document, shown)?;
            entries::remove(document, &shown.name);
            Ok(())
        })
    }

    /// The configuration checks, in the order of the checks file.
    pub fn check_rules(&self) -> &[CheckRule] {
        &self.checks
    }

    /// The configuration check called `name` (ignoring case).
    pub fn check_rule(&self, name: &str) -> Option<&CheckRule> {
        self.checks
            .iter()
            .find(|rule| checks::same(&rule.name, name))
    }

    /// Saves `rule` to the checks file, in place of `shown`, the check as the
    /// user was shown it (a rename keeps its place), or as a new one after the
    /// others when `shown` is `None`. Refused: no name, the name of another,
    /// nothing asked of any platform, a platform asked twice, an exception
    /// without a reason, and one that is not as shown in the file any more
    /// ([`EditError::ChangedSinceShown`]). What it names need not exist
    /// ([`crate::checks::rule_problem`]).
    pub fn save_check_rule(
        &mut self,
        shown: Option<&CheckRule>,
        rule: &CheckRule,
    ) -> Result<(), EditError> {
        let rule = checks::clean(rule).map_err(|message| {
            EditError::Invalid(format!("the check cannot be saved: {message}"))
        })?;
        self.edit_file(CHECKS_FILE.into(), |document| {
            if let Some(shown) = shown {
                check_as_shown(document, shown)?;
            }
            let previous = shown.map(|shown| shown.name.as_str());
            checks::write(document, previous, &rule)
                .map_err(|name| EditError::AlreadyExists(format!("check {name}")))
        })
    }

    /// Deletes the configuration check `shown`, unless it is not as shown in
    /// the file any more ([`EditError::ChangedSinceShown`]); the file goes
    /// when no check is left.
    pub fn delete_check_rule(&mut self, shown: &CheckRule) -> Result<(), EditError> {
        self.edit_file(CHECKS_FILE.into(), |document| {
            check_as_shown(document, shown)?;
            entries::remove(document, &shown.name);
            Ok(())
        })
    }

    /// The lines to send for the snippet called `name` to a session with
    /// `host` (`None`: a session to no host of the workspace). Its variables
    /// are filled from the host's fields ([`ResolvedHost::variables`]), the
    /// rest from `answers`; without values for all of them, which ones are
    /// missing ([`ExpandError::Missing`]), for the user to be asked.
    pub fn expand_snippet(
        &self,
        name: &str,
        host: Option<&HostId>,
        answers: &Variables,
    ) -> Result<Vec<String>, ExpandError> {
        let snippet = self
            .snippet(name)
            .ok_or_else(|| ExpandError::NoSuchSnippet(name.to_string()))?;
        if snippet.steps.is_some() {
            return Err(ExpandError::HasSteps(snippet.name.clone()));
        }
        let values = self.snippet_values(host, answers)?;
        snippet.expand(&values).map_err(|error| match error {
            Unfilled::Missing(missing) => ExpandError::Missing(missing),
            too_long @ Unfilled::TooLong { .. } => ExpandError::TooLong {
                name: snippet.name.clone(),
                problem: too_long.to_string(),
            },
        })
    }

    /// The values a snippet is filled with for a session to `host`: the
    /// host's, then `answers` for the gaps.
    fn snippet_values(
        &self,
        host: Option<&HostId>,
        answers: &Variables,
    ) -> Result<Variables, ExpandError> {
        let mut values = match host {
            Some(id) => self
                .resolve_host(id)
                .ok_or_else(|| ExpandError::NoSuchHost(id.clone()))?
                .variables(),
            None => Variables::new(),
        };
        values.fill_gaps(answers);
        Ok(values)
    }

    /// The steps of the snippet called `name` (#23), ready to run on a
    /// session with `host` (`None`: to no host of the workspace): filled as
    /// [`Self::expand_snippet`] fills a text, waiting for the prompt of the
    /// host's platform definition (none: [`crate::steps::DEFAULT_PROMPT`]).
    /// A snippet without steps is [`ExpandError::NoSteps`].
    pub fn plan_snippet_steps(
        &self,
        name: &str,
        host: Option<&HostId>,
        answers: &Variables,
    ) -> Result<crate::steps::StepsPlan, ExpandError> {
        self.ready_snippet_steps(name)?.plan(host, answers)
    }

    /// The steps of the snippet called `name`, to plan for one host after
    /// another ([`Self::plan_snippet_steps`]) with their patterns compiled
    /// once.
    pub(crate) fn ready_snippet_steps(
        &self,
        name: &str,
    ) -> Result<ReadySnippetSteps<'_>, ExpandError> {
        let snippet = self
            .snippet(name)
            .ok_or_else(|| ExpandError::NoSuchSnippet(name.to_string()))?;
        let Some(steps) = &snippet.steps else {
            return Err(ExpandError::NoSteps(snippet.name.clone()));
        };
        let steps = steps
            .ready()
            .map_err(|error| ExpandError::of_steps(&snippet.name, error))?;
        Ok(ReadySnippetSteps {
            workspace: self,
            name: &snippet.name,
            steps,
        })
    }

    /// The snippet `name` ready to send to each member of the multi-send
    /// group (#36), in their order: each filled with its own host's values
    /// (`hosts`; `None` for a member without a live host, which gets only
    /// the answers), then `answers` for the gaps. If any member still lacks
    /// a value, every variable some member lacks is reported once, in the
    /// snippet's order, so the user answers once for the whole group.
    pub fn expand_snippet_for_each(
        &self,
        name: &str,
        hosts: &[Option<HostId>],
        answers: &Variables,
    ) -> Result<Vec<Vec<String>>, ExpandError> {
        let mut expanded = Vec::with_capacity(hosts.len());
        let mut missing: Vec<String> = Vec::new();
        let mut held = 0;
        for host in hosts {
            match self.expand_snippet(name, host.as_ref(), answers) {
                Ok(lines) => {
                    held += lines
                        .iter()
                        .map(|line| size_of::<String>() + line.len())
                        .sum::<usize>();
                    snippets::refuse_too_much(name, held)?;
                    expanded.push(lines);
                }
                Err(ExpandError::Missing(lacking)) => missing.extend(lacking.names),
                Err(error) => return Err(error),
            }
        }
        if missing.is_empty() {
            return Ok(expanded);
        }
        let snippet = self
            .snippet(name)
            .ok_or_else(|| ExpandError::NoSuchSnippet(name.to_string()))?;
        let names = snippet
            .variables()
            .into_iter()
            .filter(|variable| missing.contains(variable))
            .collect();
        Err(ExpandError::Missing(MissingVariables { names }))
    }

    /// Files that could not be loaded, or not whole, and hosts that carry the
    /// device id of another (#534), ordered by path.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// The [`Self::problems`] of folder settings files, each with the path
    /// of its folder: what they should set for the hosts below is not, or
    /// not all, in effect (#514).
    pub(crate) fn folder_problems(&self) -> impl Iterator<Item = (&str, &Problem)> {
        self.problems.iter().filter_map(|problem| {
            let (folder, file_name) = split_path(&problem.file);
            (file_name == FOLDER_SETTINGS_FILE || is_misnamed_folder_file(file_name))
                .then_some((folder, problem))
        })
    }

    /// The host with this id, if the workspace has it.
    pub fn host(&self, id: &HostId) -> Option<&Host> {
        let (folder, _) = id.split();
        let index = *self.places.hosts.get(id)?;
        self.folder(folder)?.hosts.get(index)
    }

    /// The folder at this path (empty for the root), if the workspace has it.
    pub fn folder(&self, path: &str) -> Option<&Folder> {
        let way = self.places.folders.get(path)?;
        way.iter()
            .try_fold(&self.tree, |folder, &index| folder.folders.get(index))
    }

    /// The id of the first host (in tree order) whose id is `reference`
    /// ignoring case and Unicode form.
    pub(crate) fn host_id_ignoring_case(&self, reference: &str) -> Option<HostId> {
        self.places.lower.get(&names::folded(reference)).cloned()
    }

    /// The host `id` with the settings that apply to it: its own, else its
    /// folder's, else each parent's up to the root, else the defaults.
    pub fn resolve_host(&self, id: &HostId) -> Option<ResolvedHost> {
        let host = self.host(id)?;
        let (folder, _) = id.split();
        let mut levels = self.levels(folder)?;
        levels.push(Level::of_host(host));
        let settings = settings::resolve(&levels);
        Some(ResolvedHost {
            host: host.clone(),
            settings,
            platforms: self.platforms.clone(),
        })
    }

    /// The settings that apply to the folder at `path`, and so to what is
    /// below it unless overridden there.
    pub fn resolve_folder(&self, path: &str) -> Option<EffectiveSettings> {
        Some(settings::resolve(&self.levels(path)?))
    }

    /// The folders from the root down to the one at `path`.
    fn levels(&self, path: &str) -> Option<Vec<Level<'_>>> {
        let mut folder = &self.tree;
        let mut levels = vec![Level::of(folder)];
        if !path.is_empty() {
            for name in path.split('/') {
                folder = folder.folders.iter().find(|child| child.name == name)?;
                levels.push(Level::of(folder));
            }
        }
        Some(levels)
    }

    /// Creates folder `name` inside the folder at `parent`; returns its path.
    pub fn create_folder(&mut self, parent: &str, name: &str) -> Result<String, EditError> {
        self.existing_folder(parent)?;
        let name = check_name(name)?;
        let path = join(parent, name);
        self.ensure_free(parent, Entry::Folder(name), None)?;
        no_link_above(&self.root, &path)?;
        fs::create_dir(self.root.join(&path)).map_err(io_error(&path))?;
        self.reload()?;
        Ok(path)
    }

    /// Renames the folder at `path`; returns its new path, the hosts that
    /// moved with it and the references to them rewritten (see [`Moved`]).
    pub fn rename_folder(&mut self, path: &str, name: &str) -> Result<Moved<String>, EditError> {
        self.existing_subfolder(path, "renamed")?;
        let name = check_name(name)?;
        let (parent, old_name) = split_path(path);
        if name == old_name {
            return Ok(Moved::nothing(path.to_string()));
        }
        let new_path = join(parent, name);
        self.ensure_free(parent, Entry::Folder(name), Some(old_name))?;
        self.move_folder_to(path, new_path)
    }

    /// Moves the folder at `path`, with everything in it, into the folder at
    /// `parent`; returns its new path, the hosts that moved with it and the
    /// references to them rewritten (see [`Moved`]).
    pub fn move_folder(&mut self, path: &str, parent: &str) -> Result<Moved<String>, EditError> {
        self.existing_subfolder(path, "moved")?;
        self.existing_folder(parent)?;
        if parent == path || parent.starts_with(&format!("{path}/")) {
            return Err(EditError::Invalid(format!(
                "{path} cannot be moved into itself"
            )));
        }
        let (old_parent, name) = split_path(path);
        if old_parent == parent {
            return Ok(Moved::nothing(path.to_string()));
        }
        let new_path = join(parent, name);
        self.ensure_free(parent, Entry::Folder(name), None)?;
        self.move_folder_to(path, new_path)
    }

    /// Renames the folder at `path` to `new_path` (checked free), then
    /// rewrites what named it or its hosts.
    fn move_folder_to(&mut self, path: &str, new_path: String) -> Result<Moved<String>, EditError> {
        let hosts = moves::folder_moves(self.existing_folder(path)?, path, &new_path);
        self.rename(path, &new_path)?;
        let mut moved = Moved {
            hosts,
            ..Moved::nothing(new_path)
        };
        let to = moved.to.clone();
        self.rewrite_references(
            &mut moved,
            Some(moves::FolderMove {
                from: path,
                to: &to,
            }),
        );
        Ok(moved)
    }

    /// Deletes the folder at `path` and everything in it, files the app does
    /// not show included, to the recycle bin if so set
    /// ([`Self::set_recycle_bin`]). A folder holding any file but folder
    /// settings is only deleted with [`FolderDeletion::WithContents`]: hosts
    /// that could not be read, or a folder of scripts, are not in the tree
    /// (#516).
    ///
    /// `shown` is the folder as the user was shown it. If its hosts, folders
    /// or settings are others on disk by now, nothing is deleted
    /// ([`EditError::ChangedOutside`], #596).
    pub fn delete_folder(
        &mut self,
        shown: &Folder,
        deletion: FolderDeletion,
    ) -> Result<(), EditError> {
        let path = shown.path.as_str();
        let loaded = self.existing_subfolder(path, "deleted")?;
        let contents = self.folder_contents(path)?;
        let name = loaded.name.clone();
        let now = load_folder(&self.root.join(path), name, path.into(), &mut Vec::new());
        // Also as it is loaded: a host's file holds keys the user is not
        // shown.
        if now != *loaded || !told_alike(&now, shown) {
            return Err(EditError::ChangedOutside {
                file: path.to_string(),
                how: "was changed",
            });
        }
        let may_go = match deletion {
            FolderDeletion::IfEmpty => false,
            FolderDeletion::WithContents(told) => contents.told_as(&told),
        };
        if !contents.nothing_to_lose && !may_go {
            return Err(EditError::FolderNotEmpty {
                folder: path.to_string(),
                contents,
            });
        }
        self.discard_one(path)?;
        self.reload()
    }

    /// Sets (or with `None` or blank text, removes) the description of the
    /// folder at `path`, keeping its other settings. A settings file left
    /// empty is removed. `shown` is the description the user was shown:
    /// another one in the file by now is not written over
    /// ([`EditError::ChangedSinceShown`]).
    pub fn set_folder_description(
        &mut self,
        path: &str,
        shown: Option<&str>,
        description: Option<&str>,
    ) -> Result<(), EditError> {
        let description = normalize(description);
        self.edit_folder_file(path, |document| {
            // As the folder is loaded: one that cannot be used is none.
            let now = optional_text(document, DESCRIPTION).unwrap_or_default();
            if now == description {
                return Ok(());
            }
            if now != normalize(shown) {
                return Err(EditError::ChangedSinceShown {
                    what: format!("description of {}", folder_named(path)),
                    now: now.map(|now| Box::new(EntryNow::Description(now))),
                });
            }
            match description {
                Some(text) => set_folder_key(document, DESCRIPTION, text.into()),
                None => {
                    document.shift_remove(DESCRIPTION);
                }
            }
            Ok(())
        })
    }

    /// Sets the tags of the folder at `path`, which every host below it
    /// carries too. Blank and repeated tags are dropped. `shown` are the tags
    /// the user was shown: what `tags` adds to them and leaves out of them is
    /// done to those in the file, so that others added or removed there
    /// meanwhile stay so (#596).
    pub fn set_folder_tags(
        &mut self,
        path: &str,
        shown: &[String],
        tags: &[String],
    ) -> Result<(), EditError> {
        self.edit_folder_file(path, |document| {
            if shown == tags {
                return Ok(());
            }
            let now = match read_tags(document) {
                Ok(now) => now,
                // Shown as none: the user puts them right here.
                Err(_) if shown.is_empty() => Vec::new(),
                Err(_) => {
                    return Err(EditError::Invalid(format!(
                        "the tags of {} were changed outside the app and cannot be read any more, so nothing was written: correct them in the file first",
                        folder_named(path)
                    )))
                }
            };
            let wanted = if now == shown {
                clean_tags(tags)
            } else {
                let edited: HashSet<&String> = tags.iter().collect();
                let shown: HashSet<&String> = shown.iter().collect();
                let stays = |tag: &&String| edited.contains(tag) || !shown.contains(tag);
                let added = tags.iter().filter(|tag| !shown.contains(tag));
                let merged: Vec<String> = now.iter().filter(stays).chain(added).cloned().collect();
                clean_tags(&merged)
            };
            if wanted != now {
                write_tags(document, wanted, set_folder_key);
            }
            Ok(())
        })
    }

    /// Saves the settings the folder at `path` sets for everything below it
    /// (`None` and empty lists clear them), keeping the rest of its settings
    /// file. Text is trimmed and blank text clears a setting.
    ///
    /// `shown` are the settings the user was shown. Only those that differ in
    /// `edit` are written, so that one changed in the file meanwhile stays; if
    /// one of them was changed there too, nothing is written
    /// ([`EditError::ChangedOutside`], #596).
    pub fn save_folder_settings(
        &mut self,
        path: &str,
        shown: &Settings,
        edit: &Settings,
    ) -> Result<(), EditError> {
        self.edit_folder_file(path, |document| {
            let (now, _) = folder_settings_read(document);
            if settings::both_changed(shown, edit, &now)? {
                return Err(EditError::ChangedOutside {
                    file: join(path, FOLDER_SETTINGS_FILE),
                    how: "was changed",
                });
            }
            // What was shown comes from the window, which is not told that the
            // proxy cannot be read (#620): the file says it.
            let shown = Settings {
                unusable_proxy: now.unusable_proxy,
                ..shown.clone()
            };
            apply_settings(document, &shown, edit, set_folder_key)
        })
    }

    /// [`Self::save_folder_settings`] of an `edit` made from the settings as
    /// they are loaded now.
    pub fn write_folder_settings(&mut self, path: &str, edit: &Settings) -> Result<(), EditError> {
        let shown = self.existing_folder(path)?.settings.clone();
        self.save_folder_settings(path, &shown, edit)
    }

    /// Changes the settings file of the folder at `path` (see
    /// [`Self::edit_file`]).
    fn edit_folder_file(
        &mut self,
        path: &str,
        change: impl FnOnce(&mut Mapping) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        self.existing_folder(path)?;
        self.edit_file(join(path, FOLDER_SETTINGS_FILE), change)
    }

    /// Changes the mapping in `file` (relative to the root; a missing file
    /// is an empty mapping): it is written if the change made a difference,
    /// and removed if nothing is left in it, comments included.
    fn edit_file(
        &mut self,
        file: String,
        change: impl FnOnce(&mut Mapping) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        self.available()?;
        let full = self.root.join(&file);
        let original = if there_unless_refused(&full) || full.exists() {
            read_mapping(&full).map_err(|message| {
                EditError::Invalid(format!("{file} cannot be updated: {message}"))
            })?
        } else {
            Mapping::new()
        };
        let mut document = original.clone();
        change(&mut document)?;
        if in_place::same(&document, &original) {
            return Ok(());
        }
        self.write_mapping(&file, &document)?;
        self.reload()
    }

    /// Writes `document` to `file` (relative to the root). Of a file that is
    /// there, only the lines that hold what differs are changed
    /// ([`in_place`], #533); a file that says nothing after that is removed.
    /// Refuses with [`EditError::LosesComments`] if a comment would go that
    /// may not.
    fn write_mapping(&self, file: &str, document: &Mapping) -> Result<(), EditError> {
        let Some(new) = self.rewritten(file, document)? else {
            return new_mapping(&self.root, file, document, Put::Replace);
        };
        if !self.may_go(&new) {
            return Err(EditError::LosesComments(vec![new.loss]));
        }
        if document.is_empty() && !new.has_comments {
            no_link_above(&self.root, file)?;
            return fs::remove_file(self.root.join(file)).map_err(io_error(file));
        }
        write_text(&self.root, file, &new.text)
    }

    /// The text `file` gets to hold `document`; `None` if it is not there.
    fn rewritten(&self, file: &str, document: &Mapping) -> Result<Option<NewText>, EditError> {
        let text = match read_text(&self.root.join(file)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(file)(error)),
        };
        let new = in_place::rewrite(&text, document).map_err(|message| {
            EditError::Invalid(format!("{file} cannot be updated: {message}"))
        })?;
        // Here too, so that an edit of several files is refused whole.
        check_size(file, &new.text)?;
        Ok(Some(NewText {
            has_comments: new.has_comments(),
            text: new.text,
            loss: LostComments {
                file: file.to_string(),
                comments: new.lost,
            },
        }))
    }

    /// Whether every comment `new` leaves out may go.
    fn may_go(&self, new: &NewText) -> bool {
        let LostComments { file, comments } = &new.loss;
        let mut allowed: HashMap<&str, usize> = HashMap::new();
        let let_go = self.comments_let_go.iter();
        for comment in let_go
            .filter(|let_go| let_go.file == *file)
            .flat_map(|let_go| &let_go.comments)
        {
            *allowed.entry(comment).or_default() += 1;
        }
        comments
            .iter()
            .all(|comment| match allowed.get_mut(comment.as_str()) {
                Some(count) if *count > 0 => {
                    *count -= 1;
                    true
                }
                _ => false,
            })
    }

    /// Makes `edit`, which was refused with [`EditError::LosesComments`],
    /// again, now that the user lets the comments go that it named (`lost`).
    /// That counts for these comments of these files and for this edit only,
    /// whether it is made or refused.
    ///
    /// The edit must be the one that was refused, on the workspace as it was
    /// then: who asks the user in between compares [`Self::revision`].
    pub fn letting_comments_go<T>(
        &mut self,
        lost: Vec<LostComments>,
        edit: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.comments_let_go = lost;
        let result = edit(self);
        self.comments_let_go.clear();
        result
    }

    /// Creates host `name` with its management address in the folder at
    /// `folder`; returns its id.
    pub fn create_host(
        &mut self,
        folder: &str,
        name: &str,
        address: &str,
    ) -> Result<HostId, EditError> {
        self.create_host_with(folder, name, address, &Settings::default())
    }

    /// [`Self::create_host`] with `settings` of its own: the file is
    /// written once, whole, so nothing ever reads the host without them
    /// (#409).
    pub(crate) fn create_host_with(
        &mut self,
        folder: &str,
        name: &str,
        address: &str,
        settings: &Settings,
    ) -> Result<HostId, EditError> {
        self.existing_folder(folder)?;
        let name = check_name(name)?;
        let address = required_address(address)?;
        one_address(address)?;
        self.ensure_free(folder, Entry::Host(name), None)?;
        let file = join(folder, &format!("{name}.{HOST_EXTENSION}"));
        let mut document = Mapping::new();
        document.insert(ADDRESS.into(), address.into());
        apply_settings(&mut document, &Settings::default(), settings, set_key)?;
        self.write_mapping(&file, &document)?;
        self.reload()?;
        Ok(HostId::new(file))
    }

    /// Renames the host `id`: its file (keeping the extension) and, if the
    /// file names it explicitly, its `name`. Returns its new id and the
    /// references to it rewritten (see [`Moved`]).
    pub fn rename_host(&mut self, id: &HostId, name: &str) -> Result<Moved<HostId>, EditError> {
        let host = self.existing_host(id)?.clone();
        let name = check_name(name)?;
        let (folder, file_name) = id.split();
        let extension = file_name
            .rsplit_once('.')
            .map_or(HOST_EXTENSION, |(_, e)| e);
        let new_id = HostId::new(join(folder, &format!("{name}.{extension}")));
        let rewrites_name = host.document.contains_key(NAME) && host.name != name;
        if rewrites_name {
            // The file is written from what was loaded.
            self.unchanged_on_disk(&host)?;
        }
        if new_id != *id {
            self.ensure_free(folder, Entry::Host(name), Some(file_name))?;
        }
        // The new `name:` goes into the file where it is, whole, and only
        // then is the file moved (#412): each step is one rename, so a
        // reader sees the host once, never its old document under its new
        // file name. Between the two it reads the host under its new name
        // and old file name, a file it can load as it is.
        no_link_above(&self.root, id.as_str())?;
        if rewrites_name {
            let mut document = host.document;
            document.insert(NAME.into(), name.into());
            self.write_mapping(id.as_str(), &document)?;
        }
        if new_id != *id {
            if let Err(error) =
                fs::rename(self.root.join(id.as_str()), self.root.join(new_id.as_str()))
            {
                // The file may hold its new name already: take it in as it
                // is, so the next save does not find it changed outside.
                self.reload()?;
                return Err(io_error(id.as_str())(error));
            }
        }
        self.reload()?;
        Ok(self.moved_host(id, new_id))
    }

    /// Moves the host `id` into the folder at `folder`; its file is moved
    /// unchanged. Returns its new id and the references to it rewritten
    /// (see [`Moved`]).
    pub fn move_host(&mut self, id: &HostId, folder: &str) -> Result<Moved<HostId>, EditError> {
        self.existing_host(id)?;
        self.existing_folder(folder)?;
        let (old_folder, file_name) = id.split();
        if old_folder == folder {
            return Ok(Moved::nothing(id.clone()));
        }
        let stem = yaml_stem(file_name).unwrap_or(file_name);
        self.ensure_free(folder, Entry::Host(stem), None)?;
        let new_id = HostId::new(join(folder, file_name));
        self.rename(id.as_str(), new_id.as_str())?;
        Ok(self.moved_host(id, new_id))
    }

    /// The host `from` is now `to` (on disk and loaded): rewrites what
    /// named it.
    fn moved_host(&mut self, from: &HostId, to: HostId) -> Moved<HostId> {
        let mut moved = Moved::nothing(to.clone());
        if *from != to {
            moved.hosts.push(HostMove {
                from: from.clone(),
                to,
            });
            self.rewrite_references(&mut moved, None);
        }
        moved
    }

    /// Deletes the file of the host `shown`, to the recycle bin if so set
    /// ([`Self::set_recycle_bin`]), unless the host is not as shown any more
    /// ([`EditError::ChangedOutside`], #596).
    pub fn delete_host(&mut self, shown: &Host) -> Result<(), EditError> {
        self.unchanged_since_shown(shown)?;
        self.discard_one(shown.id.as_str())?;
        self.reload()
    }

    /// Saves `host`, made from `shown`, as [`Self::write_host`] does, unless
    /// `shown` is not the host loaded now: a change from outside the app that
    /// whoever edited it had not heard of yet would be undone
    /// ([`EditError::ChangedOutside`], #521).
    pub fn save_host(&mut self, shown: &Host, host: &Host) -> Result<(), EditError> {
        self.loaded_as_shown(&host.id, shown)?;
        self.write_host(host)
    }

    /// The host `id`, if it is loaded as `shown`.
    fn loaded_as_shown(&self, id: &HostId, shown: &Host) -> Result<&Host, EditError> {
        let current = self.existing_host(id)?;
        if !told_alike(shown, current) {
            return Err(EditError::ChangedOutside {
                file: id.to_string(),
                how: "was changed",
            });
        }
        Ok(current)
    }

    /// Fails if the host is not `shown` any more, loaded or in its file.
    fn unchanged_since_shown(&self, shown: &Host) -> Result<(), EditError> {
        self.unchanged_on_disk(self.loaded_as_shown(&shown.id, shown)?)
    }

    /// Saves `host`'s fields to its file (to rename or move it, see
    /// [`Self::rename_host`] and [`Self::move_host`]).
    ///
    /// Text is trimmed and blank text clears a field; blank and repeated
    /// tags and empty custom rows are dropped. Keys of the file that the
    /// host does not model are kept, and only the lines of the fields that
    /// changed are written (#533): the comments, blank lines and quotes of
    /// the rest stay. If nothing changed, the file is not touched at all. A
    /// save that would remove a comment is refused until it may go
    /// ([`EditError::LosesComments`]).
    ///
    /// A file changed, broken or removed outside the app since it was loaded
    /// is not written over ([`EditError::ChangedOutside`]).
    ///
    /// Only that host is taken in again, as its file now reads (#146): the
    /// rest of the workspace is not read again, so a save costs the same
    /// with 20 000 hosts as with ten. Where that cannot be done in place (the
    /// file no longer reads as a host, or its name and so its place in the
    /// tree changed) the whole workspace is read again, as before.
    pub fn write_host(&mut self, host: &Host) -> Result<(), EditError> {
        let current = self.existing_host(&host.id)?;
        let document = updated_document(current, host)?;
        if in_place::same(&document, &current.document) {
            return Ok(());
        }
        self.unchanged_on_disk(current)?;
        self.write_mapping(host.id.as_str(), &document)?;
        // Changes from outside that are reported but not yet read, or that
        // nothing reports, must not be left out by taking in this one file:
        // the whole workspace is read again, with them.
        if !self.outside_pending && !self.unwatched && self.take_in_written_host(&host.id) {
            Ok(())
        } else {
            self.reload()
        }
    }

    /// Notes a batch of changes that the [`WorkspaceWatcher`] reported, and
    /// returns whether the workspace must be read again for it: false only
    /// when the batch is the app's own save ([`Self::agrees_with_disk`]) and
    /// no earlier batch is still waiting to be read. Otherwise the batch
    /// waits ([`Self::awaits_reload`]) until the workspace is read again
    /// ([`Self::refresh_with`], or any edit that reads everything), and
    /// until then every save reads the whole workspace again too, so that
    /// a save made while the owner loads the workspace without holding it
    /// cannot leave those changes out (#146).
    pub fn note_changes(&mut self, changed: &[String]) -> bool {
        if self.has_read(changed) {
            return false;
        }
        self.expect_reload();
        true
    }

    /// Whether a batch of changes needs no reading, as
    /// [`Self::note_changes`] says it, noting nothing: for an owner that
    /// must copy the workspace to change it (#494).
    pub fn has_read(&self, changed: &[String]) -> bool {
        !self.outside_pending && self.agrees_with_disk(changed)
    }

    /// Notes changes from outside that [`Self::has_read`] says are not read
    /// yet.
    pub fn expect_reload(&mut self) {
        self.outside_pending = true;
    }

    /// Whether changes from outside were noted ([`Self::note_changes`]) and
    /// are not yet read. An owner whose load was overtaken by an edit (the
    /// revision moved) loads again while this holds.
    pub fn awaits_reload(&self) -> bool {
        self.outside_pending
    }

    /// Says that no [`WorkspaceWatcher`] reports changes from outside (it
    /// could not start): every save then reads the whole workspace again,
    /// as before #146, so that a save still takes in what changed outside.
    pub fn set_unwatched(&mut self, unwatched: bool) {
        self.unwatched = unwatched;
    }

    /// Takes in the host file `id` as it reads on disk now, just after the
    /// app wrote it, in place of the host loaded from it, as a reload would
    /// (the same parsing, its index entry rebuilt, a new revision). The file
    /// is read back rather than the document written trusted, so that what
    /// is in memory is what is on disk. Returns false, changing nothing,
    /// where a reload is needed instead: the file does not read as a host,
    /// the host's name changed (its place among its folder's hosts, and
    /// which of two names in two Unicode forms counts as the first, depend
    /// on it), or the save may have changed the [`Self::problems`]: the file
    /// has or had one, or the host is another device's of a sync (#624).
    fn take_in_written_host(&mut self, id: &HostId) -> bool {
        let (folder_path, file_name) = id.split();
        let Some(stem) = yaml_stem(file_name) else {
            return false;
        };
        let Ok(document) = read_mapping(&self.root.join(id.as_str())) else {
            return false;
        };
        if self.problems.iter().any(|known| known.file == id.as_str()) {
            return false;
        }
        // A key misspelt or a forward left out is a problem to show.
        if !misspelt::in_host(&document).is_empty() {
            return false;
        }
        let Ok((fresh, dropped)) = host_from_document(id.clone(), stem, document) else {
            return false;
        };
        if !dropped.is_empty() {
            return false;
        }
        let Some(&index) = self.places.hosts.get(id) else {
            return false;
        };
        let Some(way) = self.places.folders.get(folder_path) else {
            return false;
        };
        let Some(folder) = way.iter().try_fold(&mut self.tree, |folder, &index| {
            folder.folders.get_mut(index)
        }) else {
            return false;
        };
        match folder.hosts.get_mut(index) {
            Some(slot)
                if slot.id == *id
                    && slot.name == fresh.name
                    && synced_as(slot) == synced_as(&fresh) =>
            {
                *slot = fresh;
            }
            _ => return false,
        }
        let roles = &self.roles;
        let indexed = self.index.replace(&self.tree, id, |role| {
            roles::find(roles, role).map(|found| found.name.clone())
        });
        if !indexed {
            // Cannot happen with the index built from this tree; read
            // everything again rather than keep an index that disagrees.
            return false;
        }
        self.revision += 1;
        true
    }

    /// Fails if `host`'s file no longer holds what was loaded from it.
    fn unchanged_on_disk(&self, host: &Host) -> Result<(), EditError> {
        let path = self.root.join(host.id.as_str());
        let changed = |how| EditError::ChangedOutside {
            file: host.id.to_string(),
            how,
        };
        if !there_unless_refused(&path) {
            return Err(changed("was removed or moved"));
        }
        let read = match read_text(&path) {
            Ok(text) => parse_mapping(&text),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::FileTooLarge | io::ErrorKind::InvalidData
                ) =>
            {
                Err(error.to_string())
            }
            // Another program holds it: nobody knows whether it was changed.
            Err(error) => return Err(io_error(host.id.as_str())(error)),
        };
        match read {
            Ok(document) if in_place::same(&document, &host.document) => Ok(()),
            Ok(_) => Err(changed("was changed")),
            Err(_) => Err(changed("was changed and cannot be read now")),
        }
    }

    /// Whether the files `changed` (a batch the [`WorkspaceWatcher`]
    /// reported) hold on disk exactly what is loaded from them: each is a
    /// loaded host's file, and reads as that host's document. Then a
    /// [`Self::refresh`] would find nothing new, and the owner can skip
    /// reading the whole workspace again: the batch was the app's own save
    /// (#146). Anything else gives false, so the workspace is read again:
    /// an empty batch (the system lost track), a folder, a file that is not
    /// a loaded host's (new, settings, roles, ...), or one removed, changed
    /// or unreadable. Only the files named are read, and a batch of more
    /// than a few files (a checkout, a formatter) is taken for a change
    /// without reading them: the owner holds the workspace meanwhile.
    pub fn agrees_with_disk(&self, changed: &[String]) -> bool {
        !changed.is_empty()
            && changed.len() <= AGREES_AT_MOST
            && changed.iter().all(|file| {
                self.host(&HostId::new(file.as_str())).is_some_and(|host| {
                    read_mapping(&self.root.join(file))
                        .is_ok_and(|document| in_place::same(&document, &host.document))
                })
            })
    }

    /// Loads the workspace again from its files, after changes made outside
    /// the app (see [`WorkspaceWatcher`]). Returns whether anything differs
    /// from what was loaded before: the tree, a host file's content, the
    /// roles, the filters or the problems. After the app's own edits it
    /// finds nothing, as each edit already reloaded.
    ///
    /// If the folder can no longer be opened, or now holds another
    /// workspace (its [`WORKSPACE_FILE`] names another id, or none, where
    /// the open one had one), the workspace is left as it was, it says why
    /// ([`Self::unavailable`], a new revision when that changes) and every
    /// edit is refused with that reason until a refresh loads it again.
    pub fn refresh(&mut self) -> Result<bool, OpenError> {
        let fresh = Self::load_again(self.opened_root());
        self.refresh_with(fresh)
    }

    /// [`Self::refresh`] with `fresh`, the workspace loaded again from this
    /// one's root ([`Self::load_again`]), so that the owner can
    /// load it without holding this one (loading 20 000 hosts takes
    /// seconds). `fresh` must have been loaded after the last edit of this
    /// one (compare [`Self::revision`]) and after the changes noted
    /// ([`Self::note_changes`]), which it then takes as read.
    pub fn refresh_with(&mut self, fresh: Result<Self, OpenError>) -> Result<bool, OpenError> {
        let fresh = match fresh {
            Ok(fresh) => fresh,
            Err(error) => {
                let unavailable = match fs::read_dir(&self.root) {
                    Err(io) => Unavailable::unreachable(&self.root, &io),
                    Ok(_) => Unavailable::Unreachable {
                        reason: error.reason.clone(),
                    },
                };
                self.set_unavailable(Some(unavailable));
                return Err(error);
            }
        };
        if let Some(id) = &self.id {
            if fresh.id.as_ref() != Some(id) {
                let unavailable = Unavailable::OtherWorkspace {
                    id: fresh.id.clone(),
                };
                let error = OpenError {
                    path: self.root.clone(),
                    reason: unavailable.to_string(),
                };
                self.set_unavailable(Some(unavailable));
                return Err(error);
            }
        }
        let changed = self.unavailable.is_some()
            || fresh.tree != self.tree
            || fresh.id != self.id
            || fresh.roles != self.roles
            || fresh.filters != self.filters
            || fresh.highlights != self.highlights
            || fresh.platforms != self.platforms
            || fresh.snippets != self.snippets
            || fresh.buttons != self.buttons
            || fresh.jobs != self.jobs
            || fresh.checks != self.checks
            || fresh.problems != self.problems;
        if changed {
            self.replace_with(fresh);
        } else {
            // The order of the keys in a host's file may differ all the same,
            // and a save compares it.
            self.tree = fresh.tree;
        }
        // `fresh` was loaded after the changes noted: they are read.
        self.outside_pending = false;
        Ok(changed)
    }

    fn reload(&mut self) -> Result<(), EditError> {
        let fresh = Self::load_again(self.opened_root()).map_err(|error| EditError::Io {
            file: ".".into(),
            source: io::Error::other(error.reason),
        })?;
        self.replace_with(fresh);
        Ok(())
    }

    /// Takes the freshly loaded `fresh` as the next revision of this one.
    fn replace_with(&mut self, fresh: Self) {
        let revision = self.revision + 1;
        let unwatched = self.unwatched;
        let recycle_bin = self.recycle_bin;
        // An edit may read what it wrote and go on.
        let comments_let_go = std::mem::take(&mut self.comments_let_go);
        *self = Self {
            revision,
            unwatched,
            recycle_bin,
            comments_let_go,
            ..fresh
        };
    }

    fn existing_folder(&self, path: &str) -> Result<&Folder, EditError> {
        self.available()?;
        self.folder(path)
            .ok_or_else(|| EditError::NotFound(path.to_string()))
    }

    /// A folder other than the root, which cannot be `what` from inside.
    fn existing_subfolder(&self, path: &str, what: &str) -> Result<&Folder, EditError> {
        if path.is_empty() {
            return Err(EditError::Invalid(format!(
                "the workspace folder itself cannot be {what} here"
            )));
        }
        self.existing_folder(path)
    }

    fn existing_host(&self, id: &HostId) -> Result<&Host, EditError> {
        self.available()?;
        self.host(id)
            .ok_or_else(|| EditError::NotFound(id.to_string()))
    }

    /// Fails if the folder at `folder` already has an entry that `entry`
    /// would clash with, other than `except` (the entry being renamed).
    /// Names are compared ignoring case, as on Windows and macOS, and
    /// Unicode form ([`names`]).
    fn ensure_free(
        &self,
        folder: &str,
        entry: Entry<'_>,
        except: Option<&str>,
    ) -> Result<(), EditError> {
        let dir = self.root.join(folder);
        let entries = fs::read_dir(&dir).map_err(io_error(folder))?;
        let (name, file_name) = match entry {
            Entry::Folder(name) => (name, None),
            Entry::Host(name) => (name, Some(format!("{name}.{HOST_EXTENSION}"))),
        };
        let same = names::same_name;
        for existing in entries {
            let existing = existing.map_err(io_error(folder))?;
            let existing_name = existing.file_name().to_string_lossy().into_owned();
            if Some(existing_name.as_str()) == except {
                continue;
            }
            let clash = match &file_name {
                None => same(&existing_name, name),
                Some(file_name) => {
                    same(&existing_name, file_name)
                        || (yaml_stem(&existing_name).is_some_and(|stem| same(stem, name))
                            // Windows would open the device to look at it.
                            && !is_device_name(&existing_name)
                            && plain_file::is_file(&existing.path()))
                }
            };
            if clash {
                return Err(EditError::AlreadyExists(join(folder, &existing_name)));
            }
        }
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), EditError> {
        no_link_above(&self.root, from)?;
        no_link_above(&self.root, to)?;
        fs::rename(self.root.join(from), self.root.join(to)).map_err(io_error(from))?;
        self.reload()
    }
}

impl<'a> Level<'a> {
    fn of(folder: &'a Folder) -> Self {
        Self {
            origin: Origin::Folder {
                path: folder.path.clone(),
            },
            settings: &folder.settings,
            tags: &folder.tags,
        }
    }

    fn of_host(host: &'a Host) -> Self {
        Self {
            origin: Origin::Host,
            settings: &host.settings,
            tags: &host.tags,
        }
    }
}

/// What is about to be created under a name.
enum Entry<'a> {
    Folder(&'a str),
    Host(&'a str),
}

fn io_error(file: &str) -> impl FnOnce(io::Error) -> EditError + '_ {
    move |source| EditError::Io {
        file: if file.is_empty() { "." } else { file }.to_string(),
        source,
    }
}

/// `parent/name`, or `name` at the root.
pub(crate) fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

/// The parent path and the last name of a path.
fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Whether a file name cannot hold `c` on some system.
pub(crate) fn forbidden_in_file_names(c: char) -> bool {
    c.is_control() || "/\\:*?\"<>|".contains(c)
}

/// Whether Windows takes the file name `name` (with any extension) for a
/// device: the names Microsoft's "Naming Files" lists (with `COM0`,
/// `LPT0` and the superscript digits), and the console's `CONIN$` and
/// `CONOUT$`.
pub(crate) fn is_device_name(name: &str) -> bool {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    const CONSOLE: [&str; 2] = ["CONIN$", "CONOUT$"];
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    if RESERVED
        .iter()
        .chain(&CONSOLE)
        .any(|r| stem.eq_ignore_ascii_case(r))
    {
        return true;
    }
    let numbered = |prefix: &str| {
        stem.get(..3)
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            && matches!(
                stem.get(3..),
                Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            )
    };
    numbered("COM") || numbered("LPT")
}

/// The longest folder or host name, in bytes of UTF-8. A file name is at
/// most 255 bytes on Linux and macOS (255 UTF-16 units on Windows, which
/// this keeps to as well), and the longest one the workspace makes for a
/// name is the hidden file a host is written to first, `.<name>.yaml.tmp`.
const MAX_NAME_BYTES: usize = 255 - "..yaml.tmp".len();
const _: () = assert!(MAX_NAME_BYTES == 245, "the reason below names 245");

/// A folder or host name, trimmed, if it is a file name that works on every
/// system and that the workspace format does not reserve.
fn check_name(name: &str) -> Result<&str, EditError> {
    let name = name.trim();
    let reason = if name.is_empty() {
        Some("it is empty")
    } else if name.len() > MAX_NAME_BYTES {
        Some(
            "it is too long for a file name: at most 245 bytes (245 plain letters, fewer \
             with accents or in other scripts)",
        )
    } else if name.starts_with('.') {
        Some("names starting with `.` are hidden")
    } else if name.starts_with('_') {
        Some("names starting with `_` are reserved for workspace settings")
    } else if name.chars().any(forbidden_in_file_names) {
        Some("file names cannot contain / \\ : * ? \" < > |")
    } else if name.ends_with('.') {
        Some("file names cannot end with a dot")
    } else if is_device_name(name) {
        Some("it is a reserved device name on Windows")
    } else {
        None
    };
    match reason {
        Some(reason) => Err(EditError::InvalidName {
            name: name.to_string(),
            reason,
        }),
        None => Ok(name),
    }
}

fn required_address(address: &str) -> Result<&str, EditError> {
    let address = address.trim();
    if address.is_empty() {
        return Err(EditError::Invalid("the management address is empty".into()));
    }
    Ok(address)
}

/// What is wrong with a (trimmed) management address, as New host and the
/// imports check it (#116, #131).
pub(crate) enum BadAddress<'a> {
    /// A space inside it: two addresses, or a name with a note after it.
    Space,
    /// A control character or one that does not show, or that changes the
    /// order the others show in: it is not the address it looks like.
    Hidden,
    /// A port after it, `10.0.0.1:2222` or `router1:2222` as other tools
    /// write it: the port would be taken as part of the name. One colon
    /// only, so an IPv6 address is never taken for one.
    Port { host: &'a str, port: &'a str },
}

impl BadAddress<'_> {
    /// Why `address` is refused; `port_goes` says where its port goes.
    pub(crate) fn reason(&self, address: &str, port_goes: impl FnOnce(&str) -> String) -> String {
        match self {
            Self::Space => format!(
                "the address has a space in it ({address}): write one host name or IP address"
            ),
            Self::Hidden => format!(
                "the address has an invisible character in it ({}): type it again",
                crate::names::visible(address)
            ),
            Self::Port { host, port } => {
                format!(
                    "write the address without the port ({host}){}",
                    port_goes(port)
                )
            }
        }
    }
}

/// What is wrong with `address` (trimmed), if anything.
pub(crate) fn bad_address(address: &str) -> Option<BadAddress<'_>> {
    if address.chars().any(char::is_whitespace) {
        return Some(BadAddress::Space);
    }
    if address.chars().any(crate::names::hidden) {
        return Some(BadAddress::Hidden);
    }
    let (host, port) = address.split_once(':')?;
    if host.is_empty() || port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(BadAddress::Port { host, port })
}

/// Refuses a new address with a space in it or a port after it (see
/// [`bad_address`]).
fn one_address(address: &str) -> Result<(), EditError> {
    match bad_address(address) {
        None => Ok(()),
        Some(bad) => Err(EditError::Invalid(bad.reason(address, |port| {
            format!(", then set Port to {port} in the host's details")
        }))),
    }
}

/// Trimmed text; blank is none.
fn normalize(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// `current`'s file with `edit`'s fields applied. Values that did not change
/// keep their original YAML form.
fn updated_document(current: &Host, edit: &Host) -> Result<Mapping, EditError> {
    let mut document = current.document.clone();

    let name = edit.name.trim();
    if name.is_empty() {
        return Err(EditError::Invalid("the name is empty".into()));
    }
    // A name taken from the file name stays implicit until it changes.
    if name != current.name {
        set_key(&mut document, NAME, name.into());
    }

    let address = required_address(&edit.address)?;
    if address != current.address {
        one_address(address)?;
        set_key(&mut document, ADDRESS, address.into());
    }

    apply_settings(&mut document, &current.settings, &edit.settings, set_key)?;

    for ((key, old), (_, new)) in current.text_fields().into_iter().zip(edit.text_fields()) {
        let new = normalize(new.as_deref());
        if new == *old {
            continue;
        }
        match new {
            None => {
                document.shift_remove(key);
            }
            Some(text) => {
                // `007` stays text, so the value reads back as typed.
                let value = match text.parse::<u64>() {
                    Ok(number) if key == RACK_UNIT && number.to_string() == text => number.into(),
                    _ => text.into(),
                };
                set_key(&mut document, key, value);
            }
        }
    }

    let tags = clean_tags(&edit.tags);
    // Only trimming them is not an edit of the user's.
    if edit.tags != current.tags && tags != current.tags {
        write_tags(&mut document, tags, set_key);
    }

    let pair = |field: &CustomField| (field.key.clone(), field.value.clone());
    let shown: HashSet<(String, String)> = current.custom.iter().map(pair).collect();
    let mut keys = HashSet::new();
    let mut custom: Vec<CustomField> = Vec::new();
    for field in &edit.custom {
        let field = if shown.contains(&pair(field)) {
            field.clone()
        } else {
            CustomField::new(field.key.trim(), field.value.trim())
        };
        if field.key.is_empty() {
            if field.value.is_empty() {
                continue;
            }
            return Err(EditError::Invalid(
                "a custom field has a value but no name".into(),
            ));
        }
        if !keys.insert(field.key.clone()) {
            return Err(EditError::Invalid(format!(
                "custom field `{}` appears twice",
                field.key
            )));
        }
        custom.push(field);
    }
    if custom != current.custom {
        if custom.is_empty() {
            document.shift_remove(CUSTOM);
        } else {
            let old = current.document.get(CUSTOM).and_then(Value::as_mapping);
            // By its text: a name written as a number is one too.
            let old = first_by_text(old.into_iter().flatten(), |(key, _)| key);
            let mapping = custom
                .into_iter()
                .map(|field| {
                    let unchanged = shown.contains(&pair(&field));
                    match old.get(&field.key).copied() {
                        Some((key, value)) if unchanged => (key.clone(), value.clone()),
                        Some((key, _)) => (key.clone(), field.value.into()),
                        None => (field.key.into(), field.value.into()),
                    }
                })
                .collect();
            set_key(&mut document, CUSTOM, Value::Mapping(mapping));
        }
    }

    Ok(document)
}

/// Trimmed tags without blanks or repeats.
fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    tags.iter()
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty() && seen.insert(*tag))
        .map(str::to_string)
        .collect()
}

/// `entries` by the text of what `value` gives of each, the first of those
/// that have the same; one that is no text is left out.
fn first_by_text<'a, T: Copy>(
    entries: impl Iterator<Item = T>,
    value: impl Fn(T) -> &'a Value,
) -> HashMap<String, T> {
    let mut by_text = HashMap::new();
    for entry in entries {
        if let Some(text) = scalar_text(value(entry)) {
            by_text.entry(text).or_insert(entry);
        }
    }
    by_text
}

/// Writes `tags`, or removes the key if there are none. A tag that was there
/// keeps its form.
fn write_tags(document: &mut Mapping, tags: Vec<String>, set: fn(&mut Mapping, &str, Value)) {
    if tags.is_empty() {
        document.shift_remove(TAGS);
    } else {
        let old = document.get(TAGS).and_then(Value::as_sequence);
        let old = first_by_text(old.into_iter().flatten(), |item| item);
        let list = tags
            .into_iter()
            .map(|tag| match old.get(&tag) {
                Some(&item) => item.clone(),
                None => tag.into(),
            })
            .collect();
        set(document, TAGS, Value::Sequence(list));
    }
}

/// [`set_key_in`] for host files.
fn set_key(document: &mut Mapping, key: &str, value: Value) {
    set_key_in(document, key, value, &HOST_KEY_ORDER);
}

/// [`set_key_in`] for folder settings files.
fn set_folder_key(document: &mut Mapping, key: &str, value: Value) {
    set_key_in(document, key, value, &FOLDER_KEY_ORDER);
}

/// Sets `key` in place if the document has it; otherwise inserts it after
/// the nearest key before it in `order` that the document has (or before
/// the nearest one after it, or at the end).
fn set_key_in(document: &mut Mapping, key: &str, value: Value, order: &[&str]) {
    if let Some(slot) = document.get_mut(key) {
        *slot = value;
        return;
    }
    let rank = |key: &Value| {
        key.as_str()
            .and_then(|key| order.iter().position(|known| *known == key))
    };
    let mut entries: Vec<(Value, Value)> = std::mem::take(document).into_iter().collect();
    let position = order
        .iter()
        .position(|known| *known == key)
        .and_then(|mine| {
            let ranked = entries
                .iter()
                .enumerate()
                .filter_map(|(index, (key, _))| rank(key).map(|rank| (rank, index)));
            let before = ranked.clone().filter(|(rank, _)| *rank < mine).max();
            let after = ranked.filter(|(rank, _)| *rank > mine).min();
            before
                .map(|(_, index)| index + 1)
                .or(after.map(|(_, index)| index))
        })
        .unwrap_or(entries.len());
    entries.insert(position, (key.into(), value));
    *document = entries.into_iter().collect();
}

/// What a file that is there gets instead of its text.
struct NewText {
    text: String,
    has_comments: bool,
    loss: LostComments,
}

/// Writes a YAML mapping to a new `file` (relative to `root`): put in place
/// only if nothing is there yet, else an [`io::ErrorKind::AlreadyExists`]
/// error and nothing written (#412). Imports create hosts this way.
fn create_mapping(root: &Path, file: &str, document: &Mapping) -> Result<(), EditError> {
    new_mapping(root, file, document, Put::New)
}

/// How a file written beside its target is put in place.
#[derive(Clone, Copy)]
enum Put {
    /// Over whatever is there.
    Replace,
    /// Only where nothing is.
    New,
}

fn new_mapping(root: &Path, file: &str, document: &Mapping, put: Put) -> Result<(), EditError> {
    let text = written::to_text(document).map_err(|error| EditError::Io {
        file: file.to_string(),
        source: io::Error::other(error),
    })?;
    put_text(root, file, &text, put)
}

/// Writes `text` to `file` (relative to `root`): whole to a hidden file
/// beside it, then renamed over it.
fn write_text(root: &Path, file: &str, text: &str) -> Result<(), EditError> {
    put_text(root, file, text, Put::Replace)
}

/// Refuses `text` as the content of `file` if it is more than would be read
/// back ([`MAX_FILE_BYTES`]).
fn check_size(file: &str, text: &str) -> Result<(), EditError> {
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(EditError::Invalid(format!(
            "{file} would be larger than {} MB, the most a workspace file may have, so it was \
             not saved",
            MAX_FILE_BYTES / (1024 * 1024)
        )));
    }
    Ok(())
}

fn put_text(root: &Path, file: &str, text: &str, put: Put) -> Result<(), EditError> {
    check_size(file, text)?;
    no_link_above(root, file)?;
    let mut path = root.join(file);
    if matches!(put, Put::Replace) {
        if let Some(linked) = linked_file(root, file)? {
            path = linked;
        }
    }
    let file_name = path.file_name().unwrap_or_default().to_string_lossy();
    let temporary = path.with_file_name(format!(".{file_name}.tmp"));
    write_temporary(&temporary, &path, text)
        .and_then(|()| match put {
            Put::Replace => fs::rename(&temporary, &path),
            Put::New => rename_new(&temporary, &path),
        })
        .map_err(|error| {
            let _ = fs::remove_file(&temporary);
            io_error(file)(error)
        })
}

/// Refuses to change what is at `path` (relative to `root`) when a folder on
/// the way to it is a link: folders are only read where they are none, so it
/// took the place of one since, and leads elsewhere.
fn no_link_above(root: &Path, path: &str) -> Result<(), EditError> {
    for (end, _) in path.match_indices('/') {
        let folder = &path[..end];
        // The workspace's own folder may be reached through a link.
        if folder.is_empty() {
            continue;
        }
        if fs::symlink_metadata(root.join(folder)).is_ok_and(|there| there.is_symlink()) {
            return Err(EditError::Invalid(format!(
                "{folder} is a link now, not a folder of the workspace, so nothing was changed \
                 in it: put a folder in its place"
            )));
        }
    }
    Ok(())
}

/// The file `file` leads to if it is a symbolic link, so that a save changes
/// that file and leaves the link. Only within the workspace: a workspace
/// that came from somewhere else must not name other files to write.
fn linked_file(root: &Path, file: &str) -> Result<Option<PathBuf>, EditError> {
    let path = root.join(file);
    if !fs::symlink_metadata(&path).is_ok_and(|there| there.is_symlink()) {
        return Ok(None);
    }
    plain_file::refuse_shares(&path).map_err(io_error(file))?;
    let target = fs::canonicalize(&path).map_err(io_error(file))?;
    if !target.starts_with(fs::canonicalize(root).map_err(io_error(file))?) {
        return Err(EditError::Invalid(format!(
            "{file} is a link to a file outside the workspace, so it was not saved: change that \
             file itself, or put a file in the place of the link"
        )));
    }
    Ok(Some(target))
}

/// Writes `text` to `temporary`, which is to replace `path`: with the
/// permissions of the file that is there, set before anything is in it.
fn write_temporary(temporary: &Path, path: &Path, text: &str) -> io::Result<()> {
    let mut out = crate::private::temporary(temporary)?;
    #[cfg(unix)]
    if let Ok(there) = fs::metadata(path) {
        // Some file systems have none to set.
        let _ = out.set_permissions(there.permissions());
    }
    #[cfg(not(unix))]
    let _ = path;
    out.write_all(text.as_bytes())
}

/// What `load` reads from the workspace file `file` (at the workspace root),
/// with what it cannot read; `missing` without the file, or with one that
/// cannot be read at all. Every fault becomes a problem; the rest loads.
fn load_file<T>(
    root: &Path,
    file: &str,
    problems: &mut Vec<Problem>,
    missing: impl Fn() -> T,
    load: impl FnOnce(&Mapping) -> (T, Vec<String>),
) -> T {
    let path = root.join(file);
    if !there_unless_refused(&path) {
        return missing();
    }
    let (loaded, errors) = match read_mapping(&path) {
        Ok(document) => load(&document),
        Err(message) => (missing(), vec![message]),
    };
    problems.extend(errors.into_iter().map(|message| Problem {
        file: file.into(),
        message,
    }));
    loaded
}

/// Whether the workspace-wide file at `path` is to be read: a plain file, or a
/// link whose refusal the reading reports ([`read_text`]).
fn there_unless_refused(path: &Path) -> bool {
    plain_file::refuse_shares(path).is_err_and(|error| error.kind() != io::ErrorKind::NotFound)
        || path.is_file()
}

fn compile_highlights(rules: &[ListedRule]) -> Highlighter {
    let usable: Vec<HighlightRule> = rules
        .iter()
        .filter(|listed| listed.error.is_none())
        .map(|listed| listed.rule.clone())
        .collect();
    Highlighter::new(&usable)
}

/// How many folders deep a workspace is read. Each level takes from the stack.
pub(crate) const MOST_FOLDER_LEVELS: usize = 64;

fn load_folder(dir: &Path, name: String, path: String, problems: &mut Vec<Problem>) -> Folder {
    let mut folder = Folder {
        name,
        path: path.clone(),
        description: None,
        tags: Vec::new(),
        settings: Settings::default(),
        folders: Vec::new(),
        hosts: Vec::new(),
    };
    let problem = |file: &str, message: String| Problem {
        file: if file.is_empty() {
            ".".into()
        } else {
            file.into()
        },
        message,
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            problems.push(problem(&path, format!("cannot read folder: {error}")));
            return folder;
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                problems.push(problem(&path, format!("cannot read folder: {error}")));
                continue;
            }
        };
        let entry_name = entry.file_name().to_string_lossy().into_owned();
        if entry_name.starts_with('.') {
            continue;
        }
        let entry_path = join(&path, &entry_name);
        let kind = entry.file_type().ok();
        let is_link = kind.is_some_and(|kind| kind.is_symlink());
        let is_dir = match kind {
            Some(kind) if !is_link => kind.is_dir(),
            // One that is refused is reported by the reading below.
            _ => plain_file::is_dir(&entry.path()),
        };

        if is_dir && is_link {
            // A link can point back up the tree; folders are real directories.
            problems.push(problem(
                &entry_path,
                "links to folders are not followed".into(),
            ));
        } else if is_dir && entry_path.matches('/').count() >= MOST_FOLDER_LEVELS {
            problems.push(problem(
                &entry_path,
                format!(
                    "it is more than {MOST_FOLDER_LEVELS} folders deep, so what is in it is not \
                     read"
                ),
            ));
        } else if is_dir {
            let child = load_folder(&entry.path(), entry_name, entry_path, problems);
            folder.folders.push(child);
        } else if entry_name == FOLDER_SETTINGS_FILE {
            for message in read_folder_file(&entry.path(), &mut folder) {
                problems.push(problem(&entry_path, message));
            }
        } else if is_misnamed_folder_file(&entry_name) {
            problems.push(problem(
                &entry_path,
                format!(
                    "a folder's settings are only read from `{FOLDER_SETTINGS_FILE}`: nothing in \
                     this file counts until it has that name"
                ),
            ));
        } else if entry_name.starts_with('_') {
            // Reserved for workspace-wide definitions.
        } else if let Some(stem) = yaml_stem(&entry_name) {
            match read_mapping(&entry.path()).and_then(|document| {
                for message in misspelt::in_host(&document) {
                    problems.push(problem(&entry_path, message));
                }
                host_from_document(HostId::new(entry_path.clone()), stem, document)
            }) {
                Ok((host, dropped)) => {
                    folder.hosts.push(host);
                    for message in dropped {
                        problems.push(problem(&entry_path, message));
                    }
                }
                Err(message) => problems.push(problem(&entry_path, message)),
            }
        }
    }

    folder.folders.sort_by(|a, b| by_name(&a.name, &b.name));
    folder
        .hosts
        .sort_by(|a, b| by_name(&a.name, &b.name).then_with(|| a.id.cmp(&b.id)));
    two_forms_of_one_name(&folder, problems);
    folder
}

/// Reads the folder settings file at `path` into `folder`; returns what is
/// wrong with it. Each key counts by itself: one that cannot be used is
/// left out alone (#514). A file that cannot be read at all may have said
/// anything, so the hosts below count as production, and are not connected
/// to where it may name a jump host or a proxy (#620), nor over telnet in
/// clear where it may name TLS.
fn read_folder_file(path: &Path, folder: &mut Folder) -> Vec<String> {
    let text = read_file_text(path);
    let document = match text
        .as_deref()
        .map_err(Clone::clone)
        .and_then(parse_mapping)
    {
        Ok(document) => document,
        Err(message) => {
            let settings = &mut folder.settings;
            settings.unusable_environment = true;
            [
                settings.unusable_jump_host,
                settings.unusable_proxy,
                settings.unusable_telnet_tls,
            ] = settings::may_set_a_way(text.as_deref().ok());
            let mut said = format!(
                "{message}; none of its settings count, and {}",
                settings::COUNTS_AS_PRODUCTION
            );
            if settings.unusable_jump_host || settings.unusable_proxy {
                said = format!("{said}; {}", settings::MAY_REFUSE_BELOW);
            }
            if settings.unusable_telnet_tls {
                said = format!("{said}; {}", settings::MAY_USE_TLS_BELOW);
            }
            return vec![said];
        }
    };
    let mut problems = misspelt::in_folder(&document);
    folder.description = optional_text(&document, DESCRIPTION).unwrap_or_else(|message| {
        problems.push(settings::left_out(&message));
        None
    });
    folder.tags = read_tags(&document).unwrap_or_else(|message| {
        problems.push(settings::left_out(&message));
        Vec::new()
    });
    let (settings, unusable) = folder_settings_read(&document);
    folder.settings = settings;
    problems.extend(unusable);
    problems
}

/// Whether `file_name` was meant as a folder settings file but is not read
/// as one: `_folder.yml`, or another case.
fn is_misnamed_folder_file(file_name: &str) -> bool {
    file_name != FOLDER_SETTINGS_FILE
        && yaml_stem(file_name).is_some_and(|stem| stem.eq_ignore_ascii_case("_folder"))
}

/// Adds a problem for each host file and folder of `folder` whose name is
/// another's in another Unicode form (#132): both load, but they look the
/// same in the tree. Names differing only in case are not (on Linux they
/// are two hosts that can be told apart).
fn two_forms_of_one_name(folder: &Folder, problems: &mut Vec<Problem>) {
    let mut seen: HashMap<String, (&str, &str)> = HashMap::new();
    let hosts = folder.hosts.iter().map(|host| {
        let (_, file_name) = host.id.split();
        (yaml_stem(file_name).unwrap_or(file_name), host.id.as_str())
    });
    let folders = folder
        .folders
        .iter()
        .map(|child| (child.name.as_str(), child.path.as_str()));
    for (kind, entries) in [
        ("host", hosts.collect::<Vec<_>>()),
        ("folder", folders.collect()),
    ] {
        seen.clear();
        for (name, path) in entries {
            match seen.get(&names::composed(name)) {
                // The same name with another extension is not this.
                Some(&(first_name, _)) if first_name == name => {}
                Some(&(_, first)) => problems.push(Problem {
                    file: path.to_string(),
                    message: format!(
                        "this {kind} has the name of {first} written in two Unicode forms (an \
                         accent as a character of its own, or with its letter): both are \
                         loaded, but they look the same; rename or remove one"
                    ),
                }),
                None => {
                    seen.insert(names::composed(name), (name, path));
                }
            }
        }
    }
}

/// Case-insensitive, with exact order as the tie-break.
fn by_name(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// The file name without its YAML extension, if it is a YAML file.
fn yaml_stem(file_name: &str) -> Option<&str> {
    let (stem, extension) = file_name.rsplit_once('.')?;
    let is_yaml = extension.eq_ignore_ascii_case("yaml") || extension.eq_ignore_ascii_case("yml");
    (is_yaml && !stem.is_empty()).then_some(stem)
}

/// The largest workspace file that is read or written. Nobody writes one
/// near it by hand: a larger one is a broken export, and reading it whole
/// would hold up everyone who opens the workspace (#502).
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Reads a YAML file whose top level must be a mapping (see
/// [`parse_mapping`]).
fn read_mapping(path: &Path) -> Result<Mapping, String> {
    parse_mapping(&read_file_text(path)?)
}

/// [`read_text`], its error in the words of a [`Problem`].
fn read_file_text(path: &Path) -> Result<String, String> {
    read_text(path).map_err(|error| match error.kind() {
        io::ErrorKind::FileTooLarge => error.to_string(),
        _ => format!("cannot read file: {error}"),
    })
}

/// The text of a workspace file. One above [`MAX_FILE_BYTES`] fails with
/// [`io::ErrorKind::FileTooLarge`], and no more than that is read of it. Only
/// a plain file is opened, and none that a link leads to on a network share.
fn read_text(path: &Path) -> io::Result<String> {
    // Windows would open the device itself, a serial port for example.
    #[cfg(windows)]
    if path
        .file_name()
        .is_some_and(|name| is_device_name(&name.to_string_lossy()))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows keeps this name for a device: rename the file",
        ));
    }
    plain_file::refuse_shares(path)?;
    let bytes = plain_file::read(path, MAX_FILE_BYTES).map_err(|error| match error.kind() {
        io::ErrorKind::FileTooLarge => io::Error::new(
            error.kind(),
            format!("{error}, more than any workspace file needs, so it is not read"),
        ),
        _ => error,
    })?;
    String::from_utf8(bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        )
    })
}

/// Reads YAML text whose top level must be a mapping, keeping how its
/// numbers and booleans are written ([`written`]). An empty text is an
/// empty mapping.
fn parse_mapping(text: &str) -> Result<Mapping, String> {
    // A byte order mark (some Windows editors write one) is not content.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim().is_empty() {
        return Ok(Mapping::new());
    }
    // Refused before the parser, which is slow on deep nesting (#132).
    if depth::nested_deeper_than(text, depth::MAX_NESTING) {
        return Err(format!(
            "it is nested deeper than {} levels, more than any workspace file needs, so it is \
             not read",
            depth::MAX_NESTING
        ));
    }
    depth::refuse_expanding(text)?;
    match written::parse(text) {
        Ok(Value::Mapping(mapping)) => Ok(mapping),
        Ok(Value::Null) => Ok(Mapping::new()),
        Ok(_) => Err("expected a mapping of keys to values at the top level".into()),
        Err(error) => Err(format!("invalid YAML: {error}")),
    }
}

/// The host a host file holds, and what was left out of its settings
/// ([`settings_read`]).
fn host_from_document(
    id: HostId,
    stem: &str,
    document: Mapping,
) -> Result<(Host, Vec<String>), String> {
    let name = optional_text(&document, NAME)?.unwrap_or_else(|| stem.to_string());
    let address =
        optional_text(&document, ADDRESS)?.ok_or_else(|| format!("missing `{ADDRESS}`"))?;
    let (settings, dropped) = settings_read(&document)?;
    let field = |key| detail_text(&document, key);
    let tags = read_tags(&document)?;
    let custom_error = || format!("`{CUSTOM}` must map names to text");
    let custom = match document.get(CUSTOM) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Mapping(fields)) => fields
            .iter()
            .map(|(key, value)| {
                let value = match value {
                    Value::Null => Some(String::new()),
                    value => scalar_text(value),
                };
                Some(CustomField::new(scalar_text(key)?, value?))
            })
            .collect::<Option<_>>()
            .ok_or_else(custom_error)?,
        Some(_) => return Err(custom_error()),
    };
    Ok(Host {
        id,
        name,
        address,
        vendor: field(VENDOR)?,
        model: field(MODEL)?,
        serial_number: field(SERIAL_NUMBER)?,
        site: field(SITE)?,
        building: field(BUILDING)?,
        room: field(ROOM)?,
        rack: field(RACK)?,
        rack_unit: field(RACK_UNIT)?,
        role: field(ROLE)?,
        description: field(DESCRIPTION)?,
        tags,
        custom,
        settings,
        document,
    })
    .map(|host| (host, dropped))
}

fn read_tags(document: &Mapping) -> Result<Vec<String>, String> {
    let error = || format!("`{TAGS}` must be a list of text");
    match document.get(TAGS) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Sequence(items)) => items
            .iter()
            .map(scalar_text)
            .collect::<Option<_>>()
            .ok_or_else(error),
        Some(_) => Err(error()),
    }
}

/// A key whose value, when present, must be non-empty text (a number is
/// taken as its text, as written).
fn optional_text(document: &Mapping, key: &str) -> Result<Option<String>, String> {
    let value = document.get(key);
    match value.map(plain) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.trim().to_string())),
        Some(Value::String(_)) => Err(format!("`{key}` is empty")),
        Some(Value::Number(_)) => Ok(value.and_then(scalar_text)),
        Some(_) => Err(format!("`{key}` must be text")),
    }
}

/// An optional detail field: text, a number or a boolean, taken as its
/// trimmed text; blank is unset.
fn detail_text(document: &Mapping, key: &str) -> Result<Option<String>, String> {
    match document.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => scalar_text(value)
            .map(|text| normalize(Some(&text)))
            .ok_or_else(|| format!("`{key}` must be text")),
    }
}
