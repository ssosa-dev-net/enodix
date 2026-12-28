//! The user's preferences: the app's theme, the terminal's font and
//! scrollback, how copy and paste behave (multi-line paste confirmation
//! included), whether keywords are highlighted and whether the app checks for
//! updates, and which colour scheme (and own colours) the terminal uses. They
//! live per user in the application data folder
//! (`preferences.yaml`), never in a workspace; the caller chooses that folder.
//!
//! Reading is forgiving: a value that is missing, of the wrong kind or out of
//! range falls back to (or is brought into) its allowed range on its own,
//! so a slip in a hand-edited file costs only that one value.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_norway::{Mapping, Value};

use crate::configs::GitRepositories;
use crate::credentials::SecretManager;
use crate::keymap::{self, KeyAction, ResolvedKey};
use crate::session::{
    own_name, read_own_shells, JumpSharing, OwnShell, DEFAULT_JUMP_GRACE_MINUTES,
    MAX_JUMP_GRACE_MINUTES,
};

/// The preferences file's name inside the data folder.
const FILE_NAME: &str = "preferences.yaml";

pub const DEFAULT_FONT_FAMILY: &str = "Cascadia Mono";
pub const DEFAULT_FONT_SIZE: u16 = 14;
pub const MIN_FONT_SIZE: u16 = 8;
pub const MAX_FONT_SIZE: u16 = 36;
/// The height of a terminal line, in percent of the font's own.
pub const MIN_LINE_HEIGHT: u16 = 100;
pub const MAX_LINE_HEIGHT: u16 = 160;
pub const MIN_INTERFACE_SIZE: u16 = 80;
pub const MAX_INTERFACE_SIZE: u16 = 200;
pub const DEFAULT_SCROLLBACK: u32 = 10_000;
/// Lines kept per terminal at most; each terminal holds its own.
pub const MAX_SCROLLBACK: u32 = 100_000;
/// The side view's width, in CSS pixels. (The right panel's width and
/// hidden flag of older files are ignored: host and folder details are a
/// sheet over the side view since #64.)
pub const DEFAULT_LEFT_PANEL_WIDTH: u16 = 288;
pub const MIN_PANEL_WIDTH: u16 = 200;
pub const MAX_PANEL_WIDTH: u16 = 800;
/// The most days job runs can be kept before they are deleted (#510).
pub const MAX_RUN_KEEP_DAYS: u32 = 3650;
/// The longest [`Preferences::neighbour_refresh_hours`] can be: a week.
pub const MAX_NEIGHBOUR_REFRESH_HOURS: u32 = 7 * 24;

/// The app's colours.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Light or dark, as the operating system is set (and follows it).
    #[default]
    System,
    Light,
    Dark,
}

/// The theme the app shows when it is dark. The interface owns the colours
/// (`src/themes.css`); the core keeps which one the user chose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DarkTheme {
    #[default]
    Graphite,
    Dusk,
    Ember,
    HighContrast,
    Nord,
    GruvboxDark,
    Dracula,
    SolarizedDark,
}

/// The theme the app shows when it is light.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LightTheme {
    #[default]
    Daylight,
    Fog,
    SolarizedLight,
}

/// The terminal's colour scheme (#24). The interface owns the palettes;
/// the core keeps which one the user chose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ColorScheme {
    /// The terminal colours of the theme shown.
    #[default]
    Default,
    SolarizedDark,
    SolarizedLight,
    Dracula,
    Nord,
    GruvboxDark,
}

/// What a terminal's bell does (#106).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Bell {
    /// Nothing.
    Off,
    /// A tab that is not shown gets a mark, until it is shown.
    #[default]
    Mark,
    /// A short sound, and the mark.
    Sound,
}

/// The colours the user can set on their own, over the scheme's: the
/// terminal's `background`, `foreground`, `cursor` and `selection`, and the
/// 16 ANSI colours by the names highlight rules use (`red`, `bright-cyan`).
pub const COLOR_NAMES: [&str; 20] = [
    "background",
    "foreground",
    "cursor",
    "selection",
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright-black",
    "bright-red",
    "bright-green",
    "bright-yellow",
    "bright-blue",
    "bright-magenta",
    "bright-cyan",
    "bright-white",
];

/// The window's shortcuts that can be changed (#24): the action's id and its
/// default key. Order matters: when two actions end up on one key, the
/// first listed keeps it.
pub const SHORTCUT_ACTIONS: [(&str, &str); 11] = [
    ("quick-open", "Ctrl+K"),
    ("switch-tab", "Ctrl+Shift+O"),
    ("close-tab", "Ctrl+Shift+W"),
    ("toggle-group", "Ctrl+Shift+M"),
    ("open-in-window", "Ctrl+Shift+N"),
    ("toggle-side-view", "Ctrl+Shift+B"),
    ("preferences", "Ctrl+,"),
    ("edit-host", "Ctrl+Shift+E"),
    ("details", "Ctrl+Shift+D"),
    ("command-window", "Ctrl+Shift+Y"),
    // Arms "send the next key as it is" (#101): the next key goes to the
    // session raw, so Ctrl+V sends 0x16.
    ("send-next-key", "Ctrl+Shift+Q"),
];

/// Actions whose default key gives way to the user's own bindings (#119): a
/// snippet key or another action the user put on that chord wins, and the
/// action is left without a key. A default added after users made their
/// bindings must never take a key from what they set.
pub const YIELDING_ACTIONS: [&str; 2] = ["command-window", "send-next-key"];

/// Keys the app keeps for itself, with what each does: copy and paste, the
/// terminal search, the tab keys, the font size and the side views. No
/// shortcut or snippet can be bound to one (they would never fire, or would
/// take copy and paste from the terminal). The interface is served this list.
pub const RESERVED_KEYS: &[(&str, &str)] = &[
    ("Ctrl+C", "copies the selection or interrupts"),
    ("Ctrl+Shift+C", "copies"),
    ("Ctrl+Insert", "copies"),
    ("Ctrl+V", "pastes"),
    ("Ctrl+Shift+V", "pastes"),
    ("Ctrl+Shift+F", "searches the scrollback"),
    ("Ctrl+Shift+A", "selects all the scrollback"),
    ("Ctrl+Shift+K", "clears the scrollback"),
    ("Ctrl+Shift+X", "saves the scrollback as text"),
    ("Ctrl+Tab", "goes to the next tab"),
    ("Ctrl+Shift+Tab", "goes to the previous tab"),
    ("Ctrl+PageDown", "goes to the next tab"),
    ("Ctrl+PageUp", "goes to the previous tab"),
    ("Ctrl+Shift+PageDown", "moves the tab right"),
    ("Ctrl+Shift+PageUp", "moves the tab left"),
    ("Ctrl+=", "enlarges the font"),
    ("Ctrl+Shift+=", "enlarges the font"),
    ("Ctrl++", "enlarges the font"),
    ("Ctrl+Shift++", "enlarges the font"),
    ("Ctrl+-", "shrinks the font"),
    ("Ctrl+0", "resets the font size"),
    ("Ctrl+Shift+H", "shows the Hosts view"),
    ("Ctrl+Shift+S", "shows the Snippets view"),
    ("Ctrl+Shift+J", "shows the Jobs view"),
    ("Ctrl+Shift+G", "shows the Backups view"),
    ("Ctrl+Shift+L", "shows the Logins view"),
];

/// What the app does with `chord` itself, if it keeps it (any spelling of
/// the chord is understood).
pub fn reserved_key(chord: &str) -> Option<&'static str> {
    let chord = normalize_chord(chord)?;
    RESERVED_KEYS
        .iter()
        .find(|(reserved, _)| *reserved == chord)
        .map(|(_, what)| *what)
}

/// A key combination in its one written form: `Ctrl+Alt+Shift+` and then the
/// key (`K`, `7`, `,`, `F5`, `Tab`, `PageUp`). Case and the order of the
/// modifiers do not matter when it is read. Nothing but a function key may
/// stand without Ctrl or Alt, so no chord can take over plain typing.
pub fn normalize_chord(chord: &str) -> Option<String> {
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    let mut key: Option<String> = None;
    // `+` itself is a key (`Ctrl++`): split off a trailing `+` first.
    let (head, plus) = match chord.trim().strip_suffix('+') {
        Some(rest) if rest.is_empty() || rest.ends_with('+') => (rest.trim_end_matches('+'), true),
        _ => (chord.trim(), false),
    };
    if plus {
        key = Some("+".into());
    }
    for part in head.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            other => {
                if key.is_some() {
                    return None;
                }
                key = Some(normalized_key(other)?);
            }
        }
    }
    let key = key?;
    let function_key = key.len() > 1 && key.starts_with('F') && key[1..].parse::<u8>().is_ok();
    if !(ctrl || alt || function_key) {
        return None;
    }
    let mut out = String::new();
    for (on, name) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift")] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(&key);
    Some(out)
}

/// The key part of a chord, in its written form, from lower case text.
fn normalized_key(key: &str) -> Option<String> {
    const NAMED: [&str; 8] = [
        "Tab", "PageUp", "PageDown", "Home", "End", "Insert", "Delete", "Space",
    ];
    if let Some(name) = NAMED.iter().find(|n| n.eq_ignore_ascii_case(key)) {
        return Some((*name).into());
    }
    if let Some(number) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        return (1..=24).contains(&number).then(|| format!("F{number}"));
    }
    let mut chars = key.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    (first.is_ascii_alphanumeric() || ",./;'[]\\-=`+".contains(first))
        .then(|| first.to_ascii_uppercase().to_string())
}

/// The side view the activity rail selected (the window's left side).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SideView {
    /// The host tree.
    #[default]
    Hosts,
    Snippets,
    Jobs,
    /// Config backups.
    Backups,
    /// Credential profiles, named secrets and the vault.
    Credentials,
}

/// A step of the terminal font size (Ctrl+scroll, Ctrl+= / Ctrl+- / Ctrl+0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontZoom {
    In,
    Out,
    Reset,
}

/// Keys the file has only when there is something to say, and the ones
/// earlier versions wrote: `save` never carries them over as unknown.
const NOT_CARRIED_OVER: [&str; 9] = [
    "own_shells",
    "custom_colors",
    "shortcuts",
    "snippet_keys",
    "config_git_repositories",
    "secret_manager_programs",
    "keymap",
    "right_panel_width",
    "right_panel_hidden",
];

/// What the user chose. Serialised with camelCase names for the interface;
/// the file uses snake_case (see `save`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    pub theme: Theme,
    /// The theme when the app is dark, and when it is light.
    pub dark_theme: DarkTheme,
    pub light_theme: LightTheme,
    /// The terminal's font, such as `Cascadia Mono` (the interface falls
    /// back to a monospace font when it is not installed).
    pub font_family: String,
    /// In CSS pixels, `MIN_FONT_SIZE..=MAX_FONT_SIZE`.
    pub font_size: u16,
    /// Percent of the font's own line, `MIN_LINE_HEIGHT..=MAX_LINE_HEIGHT`.
    pub line_height: u16,
    /// The terminal's cursor blinks.
    pub cursor_blink: bool,
    /// Whether a production host's pane has its red frame with one pane open
    /// too, not only when several are and it has the keys (#705).
    pub always_frame_production: bool,
    /// The size of everything in the window, in percent,
    /// `MIN_INTERFACE_SIZE..=MAX_INTERFACE_SIZE` (#705).
    pub interface_size: u16,
    /// The rail shows each view's name under its icon (#705).
    pub rail_names: bool,
    /// Lines each terminal keeps above the screen, `0..=MAX_SCROLLBACK`.
    pub scrollback: u32,
    /// Selecting text in a terminal copies it.
    pub copy_on_select: bool,
    /// A right click in a terminal pastes.
    pub right_click_paste: bool,
    /// Keyword highlighting in terminals, all rules at once (each rule can
    /// also be turned off on its own, in the workspace).
    pub highlighting: bool,
    /// A paste of more than one line asks first. Turning it off only
    /// applies to non-production hosts: see [`crate::paste`].
    pub confirm_multi_line_paste: bool,
    /// A single line that ends with its line break asks first (#113). Off by
    /// default, as before; a production host always asks.
    pub confirm_line_break_paste: bool,
    /// A paste, a snippet or a command window line that runs a command the
    /// command guard knows (`reload`, `write erase`: `crate::guard`, #120)
    /// asks first on hosts not marked production; production hosts always
    /// ask. On by default: most hosts are not marked (an import marks none),
    /// so off by default would leave them unguarded, and the question comes
    /// up only for the few commands that take a device down.
    pub guard_outside_production: bool,
    /// A restored layout connects its tabs at once (#104), except production
    /// hosts, which are never reconnected but by their own tab. Off by
    /// default: each tab then waits, closed.
    pub reconnect_restored_tabs: bool,
    /// The app looks for a newer release once at start (see
    /// [`crate::update`]). Off, it makes no connection on its own.
    pub check_for_updates: bool,
    /// Minutes without input after which the vault locks itself (#96),
    /// `0..=MAX_IDLE_LOCK_MINUTES`; 0 (as it starts): never.
    pub vault_lock_minutes: u32,
    /// The vault locks when the computer's session locks or the computer
    /// goes to sleep (#96). On as it starts: it only matters once the vault
    /// is on, a lock keeps every session connected, and a computer locked
    /// or asleep is one the user has walked away from. The shell watches
    /// the system; the core only locks (`VaultLocker::computer_locked`).
    pub vault_lock_with_computer: bool,
    /// A connection to a jump host, once logged in to, is used again by
    /// later sessions, jobs and tunnels through it with the same login
    /// (#125). A preference, not a workspace's setting: a shared workspace
    /// does not say how long somebody's way through a bastion stays open.
    pub share_jump_hosts: bool,
    /// Minutes such a connection is kept after its last use,
    /// `0..=MAX_JUMP_GRACE_MINUTES`; 0: it closes with its last use.
    pub jump_host_grace_minutes: u32,
    /// The side view the rail shows (`left_panel_width` is its width and
    /// `left_panel_hidden` whether it is folded away).
    pub side_view: SideView,
    /// The side view's width (pixels, `MIN_PANEL_WIDTH` to
    /// `MAX_PANEL_WIDTH`).
    pub left_panel_width: u16,
    /// The side view is folded away, for a wider terminal.
    pub left_panel_hidden: bool,
    /// The button bar (#107) of the main window is folded to a strip.
    pub button_bar_hidden: bool,
    /// The local shell a new local session opens (#22): the id of one of
    /// [`crate::session::local_shells`]. Empty: the first one (on Windows
    /// PowerShell, elsewhere the login shell).
    pub local_shell: String,
    /// The local shells of the user's own (#210), listed beside the
    /// computer's; `local_shell` names one by its id (`own:Name`). A
    /// preference, never a workspace setting: a shared workspace must not
    /// name a program for this computer to run. An older version of the app
    /// does not know the key: it opens its first shell for such an id, and
    /// leaves the list out when it saves.
    #[serde(default)]
    pub own_shells: Vec<OwnShell>,
    /// A git repository on this computer (#163) that each config backup run
    /// is committed to, one file per host and one commit per run. Empty:
    /// none, as it starts. A preference, not a workspace setting: a shared
    /// workspace must not choose a folder on someone's disk. It counts for a
    /// workspace that is not in `config_git_repositories`, and is only read:
    /// what the user chooses is kept there (#531).
    pub config_git_repository: String,
    /// Each workspace's own such repository (#531), by the workspace's id:
    /// two workspaces can have hosts of the same name. An empty one is none
    /// for that workspace, whatever `config_git_repository` says.
    #[serde(default)]
    pub config_git_repositories: BTreeMap<String, String>,
    /// The command line client run for each secret manager (#177), a full
    /// path on this computer, by [`SecretManager::key`]. One that is not
    /// here is looked for on the `PATH`. A preference, never a workspace
    /// setting: a workspace must not choose a program.
    #[serde(default)]
    pub secret_manager_programs: BTreeMap<String, String>,
    /// Where session logs are written (#151), a full path on this computer.
    /// Empty: the app's own folder, as it starts. A preference of this
    /// computer: a workspace may only suggest a folder, which counts after
    /// the user's yes (`logging::choose_root`).
    pub log_folder: String,
    /// How each log file is named (#151): text and `{host}`, `{address}`,
    /// `{protocol}`, `{user}`, `{ticket}`, `{date}`, `{time}` and the parts
    /// of the date and time (`logging::LogNameTemplate`). Empty: the
    /// default, `{date}_{time}`.
    pub log_file_name: String,
    /// A folder each finished session log is copied to (#154), a full path
    /// on this computer, and a syslog server each line of a log is sent to
    /// (`tls://host:port`, `tcp://...` or `udp://...`). Empty: none, as
    /// they start. Preferences, never workspace settings: a shared
    /// workspace must not send what devices show somewhere
    /// (`logging::read_copy_settings`).
    pub log_copy_folder: String,
    pub log_syslog: String,
    /// The git store (#163) commits configurations with their secrets
    /// masked. On as it starts.
    pub config_git_mask_secrets: bool,
    /// A configuration saved to a folder or copied out of the history
    /// window has its secrets masked (#163). Off as it starts: the user
    /// asks for a copy of the real thing.
    pub config_export_mask_secrets: bool,
    /// Days a job run is kept after its end (#510),
    /// `0..=MAX_RUN_KEEP_DAYS`; 0 (as it starts): until the user deletes
    /// it. What stays whatever its age is in [`crate::job::results::by_age`].
    /// A preference, never a workspace setting: a shared workspace does not
    /// delete what this computer keeps.
    #[serde(default)]
    pub run_keep_days: u32,
    /// Hours after which the neighbour list is brought up to date by itself
    /// (#684), `0..=MAX_NEIGHBOUR_REFRESH_HOURS`; 0 (as it starts): never,
    /// the user searches by hand. Only the hosts they searched by hand are
    /// asked again ([`crate::job::plan_refresh`]), and only the list changes.
    /// A preference, never a workspace setting: a shared workspace does not
    /// make this computer log in to anything.
    #[serde(default)]
    pub neighbour_refresh_hours: u32,
    /// The terminal's colour scheme (#24).
    pub color_scheme: ColorScheme,
    /// What a terminal's bell does (#106).
    pub bell: Bell,
    /// Colours set one by one over the scheme's, by [`COLOR_NAMES`], each
    /// `#rrggbb`. Highlight rules naming a palette colour follow them.
    pub custom_colors: BTreeMap<String, String>,
    /// Shortcuts moved off their default key (#24): action id
    /// ([`SHORTCUT_ACTIONS`]) to chord. Only changed ones are kept.
    pub shortcuts: BTreeMap<String, String>,
    /// A key that sends a snippet to the active session (#24): chord to
    /// snippet name. A chord an app shortcut uses is not kept.
    pub snippet_keys: BTreeMap<String, String>,
    /// The keymap (#101): chord to what the key does (a string, a snippet,
    /// Break or an app action), see [`crate::keymap`].
    #[serde(default)]
    pub keymap: BTreeMap<String, KeyAction>,
    /// Which keymap entries are in force and what a string sends, worked out
    /// from the rest whenever the preferences are normalised; read-only (the
    /// interface's copy is ignored) and never written to the file.
    #[serde(skip_deserializing)]
    pub keymap_resolved: BTreeMap<String, ResolvedKey>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            dark_theme: DarkTheme::default(),
            light_theme: LightTheme::default(),
            font_family: DEFAULT_FONT_FAMILY.into(),
            font_size: DEFAULT_FONT_SIZE,
            line_height: MIN_LINE_HEIGHT,
            cursor_blink: true,
            always_frame_production: false,
            interface_size: 100,
            rail_names: true,
            scrollback: DEFAULT_SCROLLBACK,
            copy_on_select: false,
            right_click_paste: false,
            highlighting: true,
            confirm_multi_line_paste: true,
            confirm_line_break_paste: false,
            guard_outside_production: true,
            reconnect_restored_tabs: false,
            check_for_updates: true,
            vault_lock_minutes: 0,
            vault_lock_with_computer: true,
            share_jump_hosts: true,
            jump_host_grace_minutes: DEFAULT_JUMP_GRACE_MINUTES,
            side_view: SideView::Hosts,
            left_panel_width: DEFAULT_LEFT_PANEL_WIDTH,
            left_panel_hidden: false,
            button_bar_hidden: false,
            local_shell: String::new(),
            own_shells: Vec::new(),
            config_git_repository: String::new(),
            config_git_repositories: BTreeMap::new(),
            secret_manager_programs: BTreeMap::new(),
            log_folder: String::new(),
            log_file_name: String::new(),
            log_copy_folder: String::new(),
            log_syslog: String::new(),
            config_git_mask_secrets: true,
            config_export_mask_secrets: false,
            run_keep_days: 0,
            neighbour_refresh_hours: 0,
            color_scheme: ColorScheme::Default,
            bell: Bell::default(),
            custom_colors: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
            snippet_keys: BTreeMap::new(),
            keymap: BTreeMap::new(),
            keymap_resolved: BTreeMap::new(),
        }
    }
}

impl Preferences {
    /// What these preferences say about confirming a paste.
    pub fn paste_rules(&self) -> crate::paste::PasteRules {
        crate::paste::PasteRules {
            confirm_multi_line: self.confirm_multi_line_paste,
            confirm_line_break: self.confirm_line_break_paste,
            guard_outside_production: self.guard_outside_production,
        }
    }

    /// Reads the preferences kept in `data_folder`, to look at. A missing or
    /// unreadable file gives the defaults; a bad value gives that value's
    /// default. Whoever saves them again takes [`Self::try_load`].
    pub fn load(data_folder: &Path) -> Self {
        Self::try_load(data_folder).unwrap_or_else(|_| Self::of(&Mapping::new()))
    }

    /// As [`Self::load`]; an error if the file is there and cannot be read,
    /// tried again for a moment (Windows: a scanner or a backup holds it).
    /// Saving over it then would lose what it holds.
    pub fn try_load(data_folder: &Path) -> io::Result<Self> {
        const TRIES: u32 = 10;
        let path = data_folder.join(FILE_NAME);
        let mut tries = 1;
        loop {
            match fs::read(&path) {
                // A damaged file is moved aside by the next save.
                Ok(bytes) => {
                    return Ok(Self::of(
                        &serde_norway::from_slice(&bytes).unwrap_or_default(),
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok(Self::of(&Mapping::new()))
                }
                Err(error) if tries == TRIES => {
                    return Err(io::Error::new(
                        error.kind(),
                        format!("{} cannot be read ({error})", path.display()),
                    ))
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
            tries += 1;
        }
    }

    /// The preferences of a file's `mapping`.
    fn of(mapping: &Mapping) -> Self {
        let defaults = Self::default();
        Self {
            theme: read(mapping, "theme").unwrap_or(defaults.theme),
            dark_theme: read(mapping, "dark_theme").unwrap_or(defaults.dark_theme),
            light_theme: read(mapping, "light_theme").unwrap_or(defaults.light_theme),
            font_family: read(mapping, "font_family").unwrap_or(defaults.font_family),
            font_size: read_number(mapping, "font_size", u16::MAX).unwrap_or(defaults.font_size),
            line_height: read_number(mapping, "line_height", u16::MAX)
                .unwrap_or(defaults.line_height),
            cursor_blink: read(mapping, "cursor_blink").unwrap_or(defaults.cursor_blink),
            always_frame_production: read(mapping, "always_frame_production")
                .unwrap_or(defaults.always_frame_production),
            interface_size: read_number(mapping, "interface_size", u16::MAX)
                .unwrap_or(defaults.interface_size),
            rail_names: read(mapping, "rail_names").unwrap_or(defaults.rail_names),
            scrollback: read_number(mapping, "scrollback", u32::MAX).unwrap_or(defaults.scrollback),
            copy_on_select: read(mapping, "copy_on_select").unwrap_or(defaults.copy_on_select),
            right_click_paste: read(mapping, "right_click_paste")
                .unwrap_or(defaults.right_click_paste),
            highlighting: read(mapping, "highlighting").unwrap_or(defaults.highlighting),
            confirm_multi_line_paste: read(mapping, "confirm_multi_line_paste")
                .unwrap_or(defaults.confirm_multi_line_paste),
            confirm_line_break_paste: read(mapping, "confirm_line_break_paste")
                .unwrap_or(defaults.confirm_line_break_paste),
            guard_outside_production: read(mapping, "guard_outside_production")
                .unwrap_or(defaults.guard_outside_production),
            reconnect_restored_tabs: read(mapping, "reconnect_restored_tabs")
                .unwrap_or(defaults.reconnect_restored_tabs),
            check_for_updates: read(mapping, "check_for_updates")
                .unwrap_or(defaults.check_for_updates),
            vault_lock_minutes: read_number(mapping, "vault_lock_minutes", u32::MAX)
                .unwrap_or(defaults.vault_lock_minutes),
            vault_lock_with_computer: read(mapping, "vault_lock_with_computer")
                .unwrap_or(defaults.vault_lock_with_computer),
            share_jump_hosts: read(mapping, "share_jump_hosts")
                .unwrap_or(defaults.share_jump_hosts),
            jump_host_grace_minutes: read_number(mapping, "jump_host_grace_minutes", u32::MAX)
                .unwrap_or(defaults.jump_host_grace_minutes),
            side_view: read(mapping, "side_view").unwrap_or(defaults.side_view),
            left_panel_width: read_number(mapping, "left_panel_width", u16::MAX)
                .unwrap_or(defaults.left_panel_width),
            left_panel_hidden: read(mapping, "left_panel_hidden")
                .unwrap_or(defaults.left_panel_hidden),
            button_bar_hidden: read(mapping, "button_bar_hidden")
                .unwrap_or(defaults.button_bar_hidden),
            local_shell: read(mapping, "local_shell").unwrap_or(defaults.local_shell),
            own_shells: read_own_shells(mapping.get("own_shells")).0,
            config_git_repository: read(mapping, "config_git_repository")
                .unwrap_or(defaults.config_git_repository),
            config_git_repositories: read_strings(mapping, "config_git_repositories"),
            secret_manager_programs: read_strings(mapping, "secret_manager_programs"),
            log_folder: read(mapping, "log_folder").unwrap_or(defaults.log_folder),
            log_file_name: read(mapping, "log_file_name").unwrap_or(defaults.log_file_name),
            log_copy_folder: read(mapping, "log_copy_folder").unwrap_or(defaults.log_copy_folder),
            log_syslog: read(mapping, "log_syslog").unwrap_or(defaults.log_syslog),
            config_git_mask_secrets: read(mapping, "config_git_mask_secrets")
                .unwrap_or(defaults.config_git_mask_secrets),
            config_export_mask_secrets: read(mapping, "config_export_mask_secrets")
                .unwrap_or(defaults.config_export_mask_secrets),
            run_keep_days: read_number(mapping, "run_keep_days", u32::MAX)
                .unwrap_or(defaults.run_keep_days),
            neighbour_refresh_hours: read_number(mapping, "neighbour_refresh_hours", u32::MAX)
                .unwrap_or(defaults.neighbour_refresh_hours),
            color_scheme: read(mapping, "color_scheme").unwrap_or(defaults.color_scheme),
            bell: read(mapping, "bell").unwrap_or(defaults.bell),
            custom_colors: read::<BTreeMap<String, Value>>(mapping, "custom_colors")
                .map(|colors| {
                    colors
                        .into_iter()
                        .filter_map(|(name, value)| Some((name, value.as_str()?.to_string())))
                        .collect()
                })
                .unwrap_or(defaults.custom_colors),
            shortcuts: read_strings(mapping, "shortcuts"),
            snippet_keys: read_strings(mapping, "snippet_keys"),
            keymap: read_keymap(mapping),
            keymap_resolved: BTreeMap::new(),
        }
        .normalized()
    }

    /// The programs the user set for the secret managers (#177).
    pub fn secret_programs(&self) -> BTreeMap<SecretManager, PathBuf> {
        SecretManager::ALL
            .into_iter()
            .filter_map(|manager| {
                let path = self.secret_manager_programs.get(manager.key())?;
                Some((manager, PathBuf::from(path)))
            })
            .collect()
    }

    /// Writes the preferences (normalised) to `data_folder`, creating the
    /// folder if needed. The file is replaced whole, never left half written.
    /// An own shell in it that cannot be read (a slip made by hand) is not
    /// among these preferences, so it is carried over as it is. So is a key
    /// this version does not know: a newer one wrote it. A damaged file is
    /// first moved aside (`preferences.yaml.damaged-` and a suffix of its
    /// own); one that cannot be read is an error, and nothing is written.
    pub fn save(&self, data_folder: &Path) -> io::Result<()> {
        let preferences = self.clone().normalized();
        let mut mapping = Mapping::new();
        let mut put = |key: &str, value: Value| {
            mapping.insert(Value::String(key.into()), value);
        };
        put(
            "theme",
            serde_norway::to_value(preferences.theme).map_err(io::Error::other)?,
        );
        put(
            "dark_theme",
            serde_norway::to_value(preferences.dark_theme).map_err(io::Error::other)?,
        );
        put(
            "light_theme",
            serde_norway::to_value(preferences.light_theme).map_err(io::Error::other)?,
        );
        put("font_family", Value::String(preferences.font_family));
        put("font_size", preferences.font_size.into());
        put("line_height", preferences.line_height.into());
        put("cursor_blink", preferences.cursor_blink.into());
        put(
            "always_frame_production",
            preferences.always_frame_production.into(),
        );
        put("interface_size", preferences.interface_size.into());
        put("rail_names", preferences.rail_names.into());
        put("scrollback", preferences.scrollback.into());
        put("copy_on_select", preferences.copy_on_select.into());
        put("right_click_paste", preferences.right_click_paste.into());
        put("highlighting", preferences.highlighting.into());
        put(
            "confirm_multi_line_paste",
            preferences.confirm_multi_line_paste.into(),
        );
        put(
            "confirm_line_break_paste",
            preferences.confirm_line_break_paste.into(),
        );
        put(
            "guard_outside_production",
            preferences.guard_outside_production.into(),
        );
        put(
            "reconnect_restored_tabs",
            preferences.reconnect_restored_tabs.into(),
        );
        put("check_for_updates", preferences.check_for_updates.into());
        put("vault_lock_minutes", preferences.vault_lock_minutes.into());
        put(
            "vault_lock_with_computer",
            preferences.vault_lock_with_computer.into(),
        );
        put("share_jump_hosts", preferences.share_jump_hosts.into());
        put(
            "jump_host_grace_minutes",
            preferences.jump_host_grace_minutes.into(),
        );
        put(
            "side_view",
            serde_norway::to_value(preferences.side_view).map_err(io::Error::other)?,
        );
        put("left_panel_width", preferences.left_panel_width.into());
        put("left_panel_hidden", preferences.left_panel_hidden.into());
        put("button_bar_hidden", preferences.button_bar_hidden.into());
        put("local_shell", Value::String(preferences.local_shell));
        let file: Mapping = crate::settings_file::read(data_folder, FILE_NAME, |text| {
            serde_norway::from_str(text).ok()
        })?
        .unwrap_or_default();
        let mut own_shells = Vec::new();
        for shell in preferences.own_shells {
            own_shells.push(serde_norway::to_value(shell).map_err(io::Error::other)?);
        }
        own_shells.extend(read_own_shells(file.get("own_shells")).1);
        if !own_shells.is_empty() {
            put("own_shells", Value::Sequence(own_shells));
        }
        put(
            "config_git_repository",
            Value::String(preferences.config_git_repository),
        );
        put("log_folder", Value::String(preferences.log_folder));
        put("log_file_name", Value::String(preferences.log_file_name));
        put(
            "log_copy_folder",
            Value::String(preferences.log_copy_folder),
        );
        put("log_syslog", Value::String(preferences.log_syslog));
        put(
            "config_git_mask_secrets",
            preferences.config_git_mask_secrets.into(),
        );
        put(
            "config_export_mask_secrets",
            preferences.config_export_mask_secrets.into(),
        );
        put("run_keep_days", preferences.run_keep_days.into());
        put(
            "neighbour_refresh_hours",
            preferences.neighbour_refresh_hours.into(),
        );
        put(
            "bell",
            serde_norway::to_value(preferences.bell).map_err(io::Error::other)?,
        );
        put(
            "color_scheme",
            serde_norway::to_value(preferences.color_scheme).map_err(io::Error::other)?,
        );
        if !preferences.custom_colors.is_empty() {
            put(
                "custom_colors",
                serde_norway::to_value(preferences.custom_colors).map_err(io::Error::other)?,
            );
        }
        for (key, map) in [
            ("shortcuts", preferences.shortcuts),
            ("snippet_keys", preferences.snippet_keys),
            (
                "config_git_repositories",
                preferences.config_git_repositories,
            ),
            (
                "secret_manager_programs",
                preferences.secret_manager_programs,
            ),
        ] {
            if !map.is_empty() {
                put(key, serde_norway::to_value(map).map_err(io::Error::other)?);
            }
        }
        if !preferences.keymap.is_empty() {
            put(
                "keymap",
                serde_norway::to_value(preferences.keymap).map_err(io::Error::other)?,
            );
        }
        for (key, value) in file {
            let known = mapping.contains_key(&key)
                || key
                    .as_str()
                    .is_none_or(|key| NOT_CARRIED_OVER.contains(&key));
            if !known {
                mapping.insert(key, value);
            }
        }
        let text = serde_norway::to_string(&mapping).map_err(io::Error::other)?;
        crate::private::make_folders(data_folder)?;
        let temporary = data_folder.join(format!("{FILE_NAME}.tmp"));
        crate::private::write(&temporary, text)?;
        fs::rename(&temporary, data_folder.join(FILE_NAME))
    }

    /// The git repositories config backups are committed to, by workspace
    /// ([`crate::configs::ConfigStore::set_git_repositories`]).
    pub fn git_repositories(&self) -> GitRepositories {
        let folder = |text: &str| {
            let text = text.trim();
            (!text.is_empty()).then(|| PathBuf::from(text))
        };
        GitRepositories {
            others: folder(&self.config_git_repository),
            own: self
                .config_git_repositories
                .iter()
                .map(|(workspace, text)| (workspace.clone(), folder(text)))
                .collect(),
        }
    }

    /// How connections to jump hosts are shared
    /// ([`crate::session::SharedJumps::set_sharing`]).
    pub fn jump_sharing(&self) -> JumpSharing {
        if self.share_jump_hosts {
            JumpSharing::for_minutes(self.jump_host_grace_minutes)
        } else {
            JumpSharing::never()
        }
    }

    /// The same preferences with every value in its allowed range: the font
    /// size and scrollback clamped, the font family trimmed (empty → the
    /// default).
    pub fn normalized(mut self) -> Self {
        self.font_size = self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.line_height = self.line_height.clamp(MIN_LINE_HEIGHT, MAX_LINE_HEIGHT);
        self.interface_size = self
            .interface_size
            .clamp(MIN_INTERFACE_SIZE, MAX_INTERFACE_SIZE);
        self.scrollback = self.scrollback.min(MAX_SCROLLBACK);
        self.vault_lock_minutes = self
            .vault_lock_minutes
            .min(crate::credentials::MAX_IDLE_LOCK_MINUTES);
        self.run_keep_days = self.run_keep_days.min(MAX_RUN_KEEP_DAYS);
        self.neighbour_refresh_hours = self
            .neighbour_refresh_hours
            .min(MAX_NEIGHBOUR_REFRESH_HOURS);
        self.jump_host_grace_minutes = self.jump_host_grace_minutes.min(MAX_JUMP_GRACE_MINUTES);
        self.left_panel_width = self
            .left_panel_width
            .clamp(MIN_PANEL_WIDTH, MAX_PANEL_WIDTH);
        let family = self.font_family.trim();
        self.font_family = if family.is_empty() {
            DEFAULT_FONT_FAMILY.into()
        } else {
            family.into()
        };
        self.local_shell = self.local_shell.trim().to_string();
        // Own shells: each with a program and a name no other has.
        let mut own_shells: Vec<OwnShell> = Vec::new();
        for shell in std::mem::take(&mut self.own_shells) {
            let mut shell = shell.normalized();
            if shell.program.is_empty() {
                continue;
            }
            let name = shell.name.clone();
            let taken = |name: &str| own_shells.iter().any(|other| other.is_named(name));
            let mut number = 2;
            while taken(&shell.name) {
                shell.name = format!("{name} ({number})");
                number += 1;
            }
            own_shells.push(shell);
        }
        self.own_shells = own_shells;
        // The default is never one that is gone.
        if own_name(&self.local_shell)
            .is_some_and(|name| !self.own_shells.iter().any(|shell| shell.is_named(name)))
        {
            self.local_shell = String::new();
        }
        self.config_git_repository = self.config_git_repository.trim().to_string();
        // "None" is only worth keeping over a repository for the others.
        let for_others = !self.config_git_repository.is_empty();
        self.config_git_repositories = std::mem::take(&mut self.config_git_repositories)
            .into_iter()
            .map(|(workspace, folder)| (workspace, folder.trim().to_string()))
            .filter(|(_, folder)| for_others || !folder.is_empty())
            .collect();
        self.secret_manager_programs = std::mem::take(&mut self.secret_manager_programs)
            .into_iter()
            .map(|(manager, path)| (manager, path.trim().to_string()))
            .filter(|(manager, path)| {
                !path.is_empty()
                    && SecretManager::ALL
                        .iter()
                        .any(|known| known.key() == manager)
            })
            .collect();
        self.log_folder = self.log_folder.trim().to_string();
        self.log_copy_folder = self.log_copy_folder.trim().to_string();
        self.log_syslog = self.log_syslog.trim().to_string();
        // A template that does not parse is not kept (the Settings panel
        // says why before it is saved).
        self.log_file_name = self.log_file_name.trim().to_string();
        if crate::logging::LogNameTemplate::parse(&self.log_file_name).is_err() {
            self.log_file_name = String::new();
        }
        self.custom_colors = self
            .custom_colors
            .into_iter()
            .filter(|(name, _)| COLOR_NAMES.contains(&name.as_str()))
            .filter_map(|(name, color)| Some((name, normalized_color(&color)?)))
            .collect();
        // Shortcuts: known actions, readable chords, none the app keeps, one
        // action per chord.
        let mut taken = Vec::new();
        let mut shortcuts = BTreeMap::new();
        for (id, _) in SHORTCUT_ACTIONS {
            if let Some(chord) = self.shortcuts.get(id).and_then(|c| normalize_chord(c)) {
                if reserved_key(&chord).is_none() && !taken.contains(&chord) {
                    taken.push(chord.clone());
                    shortcuts.insert(id.to_string(), chord);
                }
            }
        }
        self.shortcuts = shortcuts;
        // A yielding action's own default is no reason to drop a snippet key.
        let in_use: Vec<String> = SHORTCUT_ACTIONS
            .iter()
            .filter_map(|(id, default)| match self.shortcuts.get(*id) {
                Some(chord) => Some(chord.clone()),
                None => (!YIELDING_ACTIONS.contains(id)).then(|| default.to_string()),
            })
            .collect();
        self.snippet_keys = self
            .snippet_keys
            .into_iter()
            .filter_map(|(chord, snippet)| {
                let chord = normalize_chord(&chord)?;
                let snippet = snippet.trim().to_string();
                (!snippet.is_empty() && reserved_key(&chord).is_none() && !in_use.contains(&chord))
                    .then_some((chord, snippet))
            })
            .collect();
        // The keymap: readable chords, usable entries; one that clashes is
        // kept and flagged (`keymap_resolved`), never dropped.
        let mut keymap = BTreeMap::new();
        for (chord, action) in std::mem::take(&mut self.keymap) {
            let Some(chord) = normalize_chord(&chord) else {
                continue;
            };
            let action = match action {
                KeyAction::Snippet { name } => KeyAction::Snippet {
                    name: name.trim().to_string(),
                },
                KeyAction::Action { id } => KeyAction::Action {
                    id: id.trim().to_string(),
                },
                other => other,
            };
            let empty = match &action {
                KeyAction::Send { text } => text.is_empty(),
                KeyAction::Snippet { name } => name.is_empty(),
                KeyAction::Action { id } => id.is_empty(),
                KeyAction::Break => false,
            };
            if !empty {
                keymap.entry(chord).or_insert(action);
            }
        }
        self.keymap_resolved = keymap::resolve(&keymap, &self.shortcuts, &self.snippet_keys);
        self.keymap = keymap;
        self
    }

    /// Adds `shell` to the local shells of the user's own, or puts it in the
    /// place of the one named `replacing` (the default follows its name).
    /// An error if another one has its name.
    pub fn put_own_shell(
        &mut self,
        shell: OwnShell,
        replacing: Option<&str>,
    ) -> Result<(), String> {
        let place = replacing.and_then(|name| {
            self.own_shells
                .iter()
                .position(|other| other.is_named(name))
        });
        let same_name =
            |(at, other): (usize, &OwnShell)| Some(at) != place && other.is_named(&shell.name);
        if self.own_shells.iter().enumerate().any(same_name) {
            return Err(format!(
                "there is a local shell named {} already: give this one another name",
                shell.name
            ));
        }
        match place {
            Some(at) => {
                if own_name(&self.local_shell)
                    .is_some_and(|name| self.own_shells[at].is_named(name))
                {
                    self.local_shell = shell.id();
                }
                self.own_shells[at] = shell;
            }
            None => self.own_shells.push(shell),
        }
        Ok(())
    }

    /// Takes the local shell of the user's own named `name` away; the
    /// computer's first shell is the default again if it was.
    pub fn remove_own_shell(&mut self, name: &str) {
        self.own_shells.retain(|shell| !shell.is_named(name));
        *self = std::mem::take(self).normalized();
    }

    /// What the key `chord` (as written in the keymap) pastes, if it is a
    /// mapping in force whose text is sent as a paste (#374, #375).
    pub fn mapped_paste(&self, chord: &str) -> Option<keymap::MappedPaste> {
        keymap::MappedPaste::of(self.keymap_resolved.get(chord)?)
    }

    /// Every action's key now: its own if the user moved it, else its
    /// default. A yielding action ([`YIELDING_ACTIONS`]) whose default the
    /// user's snippet key or another moved action holds has no key, and is
    /// left out.
    pub fn effective_shortcuts(&self) -> BTreeMap<String, String> {
        SHORTCUT_ACTIONS
            .iter()
            .filter_map(|(id, default)| {
                if let Some(chord) = self.shortcuts.get(*id) {
                    return Some((id.to_string(), chord.clone()));
                }
                // A keymap entry in force is the user's own binding, which
                // wins over any default key (#101).
                let mapped = self
                    .keymap_resolved
                    .get(*default)
                    .is_some_and(|key| key.problem.is_none());
                let held = mapped
                    || YIELDING_ACTIONS.contains(id)
                        && (self.snippet_keys.contains_key(*default)
                            || self.shortcuts.values().any(|chord| chord == default));
                (!held).then(|| (id.to_string(), default.to_string()))
            })
            .collect()
    }

    /// Steps the font size one pixel up or down (within range), or back to
    /// the default.
    pub fn zoom(&mut self, zoom: FontZoom) {
        self.font_size = match zoom {
            FontZoom::In => self.font_size.saturating_add(1),
            FontZoom::Out => self.font_size.saturating_sub(1),
            FontZoom::Reset => DEFAULT_FONT_SIZE,
        }
        .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    }
}

/// The keymap of the file: entries that are no mapping at all are left out.
fn read_keymap(mapping: &Mapping) -> BTreeMap<String, KeyAction> {
    read::<BTreeMap<String, Value>>(mapping, "keymap")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(chord, value)| Some((chord, serde_norway::from_value(value).ok()?)))
        .collect()
}

/// The text-to-text map under `key`; entries of another kind are left out.
fn read_strings(mapping: &Mapping, key: &str) -> BTreeMap<String, String> {
    read::<BTreeMap<String, Value>>(mapping, key)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(name, value)| Some((name, value.as_str()?.to_string())))
        .collect()
}

/// `#rrggbb` in lower case for `#rgb` or `#rrggbb`, else nothing.
fn normalized_color(color: &str) -> Option<String> {
    let digits = color.trim().strip_prefix('#')?;
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        6 => Some(format!("#{}", digits.to_ascii_lowercase())),
        3 => Some(format!(
            "#{}",
            digits
                .chars()
                .flat_map(|c| [c, c])
                .collect::<String>()
                .to_ascii_lowercase()
        )),
        _ => None,
    }
}

/// The value under `key`, if present and of the right kind.
fn read<T: DeserializeOwned>(mapping: &Mapping, key: &str) -> Option<T> {
    serde_norway::from_value(mapping.get(key)?.clone()).ok()
}

/// The whole number under `key`, at most `max` (a too-large number counts
/// as `max`, so that `normalized` brings it into range).
fn read_number<T: TryFrom<u64>>(mapping: &Mapping, key: &str, max: T) -> Option<T> {
    let number = mapping.get(key)?.as_u64()?;
    Some(T::try_from(number).unwrap_or(max))
}
