//! `logins` and `proxy-login` (#387): the approvals the app gives in its
//! card of the logins that wait for a yes and in its Credentials view,
//! given from the command line on a computer that runs only `enodix-cli`
//! (an automation host with no desktop), with the same safeguards:
//!
//! - **What is approved is what was listed.** `logins list` shows every
//!   login that waits (the card's changes, control and invisible
//!   characters made visible) and the listing's digest
//!   ([`logins_digest`]). `logins accept` confirms only that listing
//!   ([`Profiles::accept_logins`]): a change made after it still waits.
//! - **Never unattended by default.** `logins accept` and `proxy-login
//!   mark` ask on the terminal. With nobody to ask, `logins accept` takes
//!   only `--expect-digest`, the digest of the exact listing it confirms,
//!   and `proxy-login mark` only `--yes` with the one secret named.
//! - **Only for a folder approved on this computer**, never in a script
//!   job, and never while the app runs (both write `login-places.json`).

use std::io::{BufRead, BufReader, Write};

use enodix_core::credentials::{
    logins_digest, proxy_login_uses, same_profile_name, AddressChange, CredentialStore,
    FolderAccess, LoginPlace, LoginPlaces, LoginWay, MemoryStore, Profiles, Secrets,
};
use enodix_core::import::netbox::visible;
use enodix_core::job::script::ScriptTargets;
use enodix_core::workspace::Workspace;
use serde::Serialize;

use crate::credentials::{
    data_folder, has_terminal, open_store_here, open_workspace, refuse_while_the_app_runs,
    seen_by_someone,
};
use crate::{option_and_value, option_value, print, unknown_option, Failure, END_OF_OPTIONS, NAME};

/// `logins list|accept ...`.
pub fn logins(args: &[String]) -> Result<(), Failure> {
    match args.first().map(String::as_str) {
        Some("list") => list_logins(&args[1..]),
        Some("accept") => accept_logins(&args[1..]),
        Some(other) => Err(Failure::Usage(format!(
            "unknown logins command {other:?} (list or accept)"
        ))),
        None => Err(Failure::Usage("logins needs list or accept".into())),
    }
}

/// `proxy-login list|mark|unmark ...`.
pub fn proxy_login(args: &[String]) -> Result<(), Failure> {
    match args.first().map(String::as_str) {
        Some("list") => list_proxy_logins(&args[1..]),
        Some("mark") => mark_proxy_login(&args[1..], true),
        Some("unmark") => mark_proxy_login(&args[1..], false),
        Some(other) => Err(Failure::Usage(format!(
            "unknown proxy-login command {other:?} (list, mark or unmark)"
        ))),
        None => Err(Failure::Usage(
            "proxy-login needs list, mark or unmark".into(),
        )),
    }
}

/// The options each command takes.
#[derive(Default)]
struct Options<'a> {
    values: Vec<&'a str>,
    profiles: Vec<&'a str>,
    proxy_logins: Vec<&'a str>,
    json: bool,
    digest: Option<&'a str>,
    yes: bool,
}

/// What a command allows besides its values.
#[derive(Clone, Copy)]
struct Allowed {
    values: usize,
    filters: bool,
    json: bool,
    digest: bool,
    yes: bool,
}

fn options<'a>(args: &'a [String], allowed: Allowed) -> Result<Options<'a>, Failure> {
    let mut found = Options::default();
    let mut options_ended = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if options_ended || !arg.starts_with('-') {
            if found.values.len() == allowed.values {
                return Err(Failure::Usage(format!("unexpected argument {arg:?}")));
            }
            found.values.push(arg);
            continue;
        }
        if arg == END_OF_OPTIONS {
            options_ended = true;
            continue;
        }
        let (option, attached) = option_and_value(arg);
        let mut value = || option_value(option, attached, &mut args);
        match option {
            "--profile" if allowed.filters => found.profiles.push(value()?),
            "--proxy-login" if allowed.filters => found.proxy_logins.push(value()?),
            "--expect-digest" if allowed.digest => {
                if found.digest.replace(value()?).is_some() {
                    return Err(Failure::Usage("--expect-digest given twice".into()));
                }
            }
            "--json" if allowed.json && attached.is_none() => found.json = true,
            "--yes" if allowed.yes && attached.is_none() => found.yes = true,
            _ => return Err(unknown_option(arg)),
        }
    }
    match found.values.len() {
        0 => Err(Failure::Usage("no workspace folder given".into())),
        given if given < allowed.values => Err(Failure::Usage("a secret name is needed".into())),
        _ => Ok(found),
    }
}

/// The workspace at `root` and where its approvals are kept, refused in a
/// script job, while the app runs, and at a folder not approved for the
/// workspace's identifier on this computer. Only read: listing never
/// makes this folder the approved one ([`pin_folder`] does, when an
/// approval is written), so a host that checks a workspace out at a new
/// path for each build is not tied to one of them by a list.
fn approved_workspace(root: &str) -> Result<(Workspace, LoginPlaces), Failure> {
    if ScriptTargets::from_environment().is_some() {
        return Err(Failure::Error(
            "this runs for a script job, and gives no approvals".into(),
        ));
    }
    let workspace = open_workspace(root)?;
    refuse_while_the_app_runs()?;
    let places = LoginPlaces::in_data_folder(&data_folder()?);
    refuse_unapproved(places.folder_access(&workspace))?;
    Ok((workspace, places))
}

/// Before an approval is written: a workspace identifier with no approved
/// folder on this computer gets this one, as when the app first opens it,
/// so the approval is never used by a copy elsewhere with the same
/// identifier.
fn pin_folder(places: &LoginPlaces, workspace: &Workspace) -> Result<(), Failure> {
    let access = places
        .note_folder(workspace)
        .map_err(|error| Failure::Error(format!("cannot read what is approved here: {error}")))?;
    refuse_unapproved(access)
}

fn refuse_unapproved(access: FolderAccess) -> Result<(), Failure> {
    if let FolderAccess::Unapproved { id, approved } = access {
        let folders: Vec<String> = approved
            .iter()
            .map(|folder| visible(&folder.display().to_string()))
            .collect();
        return Err(Failure::Error(format!(
            "this folder is not approved on this computer for the workspace {} (approved: {}): approve it in the app first; nothing here is approved for it",
            visible(&id),
            if folders.is_empty() {
                "none that can be read".to_owned()
            } else {
                folders.join(", ")
            }
        )));
    }
    Ok(())
}

/// The logins of `workspace` that wait for a yes, narrowed to the
/// profiles and proxy logins named (all of them when none is).
fn waiting(profiles: &Profiles<'_>, given: &Options<'_>) -> Result<Vec<AddressChange>, Failure> {
    let mut changes = profiles
        .logins_waiting()
        .map_err(|error| Failure::Error(error.to_string()))?;
    if !given.profiles.is_empty() || !given.proxy_logins.is_empty() {
        changes.retain(|change| {
            if change.way == LoginWay::Proxy {
                given
                    .proxy_logins
                    .iter()
                    .any(|name| name.trim().eq_ignore_ascii_case(change.name.trim()))
            } else {
                given
                    .profiles
                    .iter()
                    .any(|name| same_profile_name(name, &change.profile))
            }
        });
    }
    Ok(changes)
}

/// `logins list <workspace> [--profile <name>...] [--proxy-login <secret>...] [--json]`.
fn list_logins(args: &[String]) -> Result<(), Failure> {
    let given = options(
        args,
        Allowed {
            values: 1,
            filters: true,
            json: true,
            digest: false,
            yes: false,
        },
    )?;
    let (workspace, places) = approved_workspace(given.values[0])?;
    let store = open_store_here()?;
    let profiles = profiles_of(store.as_ref(), &workspace, places);
    let changes = waiting(&profiles, &given)?;
    let digest = logins_digest(&workspace, &changes);
    if given.json {
        let listing = Listing {
            format: 1,
            workspace: WorkspaceOf {
                root: visible(&workspace.root().display().to_string()),
                id: workspace.id().map(visible),
            },
            waiting: changes.iter().map(Waiting::of).collect(),
            digest: &digest,
        };
        let mut json = serde_json::to_string_pretty(&listing)
            .map_err(|error| Failure::Error(format!("cannot write the listing: {error}")))?;
        json.push('\n');
        return print(&json);
    }
    print(&format!("{}digest: {digest}\n", listing_text(&changes)))
}

fn profiles_of<'a>(
    store: &'a dyn CredentialStore,
    workspace: &'a Workspace,
    places: LoginPlaces,
) -> Profiles<'a> {
    Profiles::new(store, workspace)
        .for_command_line()
        .with_places(places)
}

/// The listing as the terminal shows it: one line per login.
fn listing_text(changes: &[AddressChange]) -> String {
    let mut text = match changes.len() {
        0 => "No login waits for a yes.\n".to_owned(),
        1 => "1 login waits for a yes:\n".to_owned(),
        count => format!("{count} logins wait for a yes:\n"),
    };
    for change in changes {
        text.push_str(&format!(
            "  - {}: {}\n",
            listed_as(change),
            visible(&change.to_string())
        ));
    }
    text
}

/// What a listed login is about: the host's id, or the proxy login.
fn listed_as(change: &AddressChange) -> String {
    if change.way == LoginWay::Proxy {
        format!("proxy login {}", visible(&change.name))
    } else {
        visible(change.host.as_str())
    }
}

/// `logins accept <workspace> [--profile <name>...] [--proxy-login <secret>...] [--expect-digest <digest>]`.
fn accept_logins(args: &[String]) -> Result<(), Failure> {
    let given = options(
        args,
        Allowed {
            values: 1,
            filters: true,
            json: false,
            digest: true,
            yes: false,
        },
    )?;
    let (workspace, places) = approved_workspace(given.values[0])?;
    // Asked before the vault's master password, so that nobody types it
    // for nothing.
    let mut terminal = match given.digest {
        Some(_) => None,
        None => Some(Terminal::open().ok_or_else(|| {
            Failure::Error(format!(
                "nobody can be asked here: list them with `{NAME} logins list`, read them, and give the digest it prints with --expect-digest (and the same --profile and --proxy-login); nothing was confirmed"
            ))
        })?),
    };
    let store = open_store_here()?;
    let profiles = profiles_of(store.as_ref(), &workspace, places.clone());
    let shown = waiting(&profiles, &given)?;
    if let Some(expected) = given.digest {
        let digest = logins_digest(&workspace, &shown);
        if !digest.eq_ignore_ascii_case(expected.trim()) {
            return Err(Failure::Error(format!(
                "the logins that wait are not the ones listed with that digest (they changed, or another listing was given; now {digest}): nothing was confirmed; list them again"
            )));
        }
    }
    if shown.is_empty() {
        return print("No login waits for a yes: nothing to confirm.\n");
    }
    if let Some(terminal) = &mut terminal {
        terminal.say(&listing_text(&shown));
        let answer =
            terminal.ask("Send the stored logins as listed, from now on? Type yes to confirm: ")?;
        if !answer.trim().eq_ignore_ascii_case("yes") {
            return Err(Failure::Error("nothing was confirmed".into()));
        }
    }
    pin_folder(&places, &workspace)?;
    let left = profiles
        .accept_logins(&shown)
        .map_err(|error| Failure::Error(error.to_string()))?;
    // A login listed whose host and way still wait changed after the
    // listing: it was not confirmed.
    let changed: Vec<&AddressChange> = left
        .iter()
        .filter(|still| {
            shown
                .iter()
                .any(|listed| listed.host == still.host && listed.way == still.way)
        })
        .collect();
    let confirmed = shown.len().saturating_sub(
        shown
            .iter()
            .filter(|listed| {
                changed
                    .iter()
                    .any(|still| listed.host == still.host && listed.way == still.way)
            })
            .count(),
    );
    if !changed.is_empty() {
        let said: Vec<String> = changed
            .iter()
            .map(|change| visible(&change.to_string()))
            .collect();
        return Err(Failure::Error(format!(
            "confirmed {} of {}; these changed after they were listed and still wait: {}",
            confirmed,
            shown.len(),
            said.join("; ")
        )));
    }
    print(&format!(
        "confirmed {}\n",
        match confirmed {
            1 => "1 login".to_owned(),
            count => format!("{count} logins"),
        }
    ))
}

/// `proxy-login list <workspace> [--json]`.
fn list_proxy_logins(args: &[String]) -> Result<(), Failure> {
    let given = options(
        args,
        Allowed {
            values: 1,
            filters: false,
            json: true,
            digest: false,
            yes: false,
        },
    )?;
    let (workspace, places) = approved_workspace(given.values[0])?;
    let store = open_store_here()?;
    let secrets = Secrets::new(store.as_ref(), &workspace).with_places(&places, &workspace);
    let names = secrets
        .list()
        .map_err(|error| Failure::Error(error.to_string()))?;
    let marked = secrets
        .proxy_logins()
        .map_err(|error| Failure::Error(error.to_string()))?;
    let entries: Vec<SecretEntry> = names
        .iter()
        .map(|name| SecretEntry {
            name: visible(name),
            proxy_login: marked.contains(name),
            used_by: proxy_login_uses(&workspace, name)
                .into_iter()
                .map(|found| ProxyUse {
                    host: visible(found.host.as_str()),
                    proxy: visible(&found.proxy),
                })
                .collect(),
        })
        .collect();
    if given.json {
        let mut json = serde_json::to_string_pretty(&serde_json::json!({
            "format": 1,
            "secrets": entries,
        }))
        .map_err(|error| Failure::Error(format!("cannot write the list: {error}")))?;
        json.push('\n');
        return print(&json);
    }
    let mut text = String::new();
    if entries.is_empty() {
        text.push_str("No named secret is stored for this workspace.\n");
    }
    for entry in &entries {
        text.push_str(&entry.name);
        if entry.proxy_login {
            text.push_str(" (proxy login)");
        }
        text.push('\n');
        for found in &entry.used_by {
            text.push_str(&format!(
                "  {} names it for the proxy {}\n",
                found.host, found.proxy
            ));
        }
    }
    print(&text)
}

/// `proxy-login mark <workspace> <secret> [--yes]` and `proxy-login unmark
/// <workspace> <secret>`.
fn mark_proxy_login(args: &[String], on: bool) -> Result<(), Failure> {
    let given = options(
        args,
        Allowed {
            values: 2,
            filters: false,
            json: false,
            digest: false,
            yes: on,
        },
    )?;
    let name = given.values[1].trim();
    let (workspace, places) = approved_workspace(given.values[0])?;
    if !on {
        // Unmarking reads no secret: no store, no master password.
        let nothing = MemoryStore::new();
        Secrets::new(&nothing, &workspace)
            .with_places(&places, &workspace)
            .mark_proxy_login(name, false)
            .map_err(|error| Failure::Error(error.to_string()))?;
        return print(&format!(
            "{} is not a proxy login on this computer: it is sent to no proxy\n",
            visible(name)
        ));
    }
    let mut terminal = if given.yes {
        None
    } else {
        Some(Terminal::open().ok_or_else(|| {
            Failure::Error(format!(
                "nobody can be asked here: give --yes to mark the secret {} named on the command line; nothing was marked",
                visible(name)
            ))
        })?)
    };
    let store = open_store_here()?;
    let secrets = Secrets::new(store.as_ref(), &workspace).with_places(&places, &workspace);
    if !secrets
        .list()
        .map_err(|error| Failure::Error(error.to_string()))?
        .iter()
        .any(|stored| stored.eq_ignore_ascii_case(name))
    {
        return Err(Failure::Error(format!(
            "there is no secret called {} stored for this workspace on this computer",
            visible(name)
        )));
    }
    if let Some(terminal) = &mut terminal {
        let uses = proxy_login_uses(&workspace, name);
        let mut text = if uses.is_empty() {
            format!(
                "Mark {} as a proxy login? No host names it as its proxy login now.\n",
                visible(name)
            )
        } else {
            format!(
                "Mark {} as a proxy login? It would go to these proxies, for these hosts:\n",
                visible(name)
            )
        };
        for found in &uses {
            text.push_str(&format!(
                "  - {} through the proxy {}\n",
                visible(found.host.as_str()),
                visible(&found.proxy)
            ));
        }
        text.push_str(
            "Its first use at each proxy would still wait for a yes (logins list, logins accept).\n",
        );
        terminal.say(&text);
        let answer = terminal.ask(&format!(
            "Mark {} as a proxy login, only if it was made to log in to a proxy? Type yes to confirm: ",
            visible(name)
        ))?;
        if !answer.trim().eq_ignore_ascii_case("yes") {
            return Err(Failure::Error("nothing was marked".into()));
        }
    }
    pin_folder(&places, &workspace)?;
    secrets
        .mark_proxy_login(name, true)
        .map_err(|error| Failure::Error(error.to_string()))?;
    print(&format!(
        "{} is a proxy login on this computer; its first use at a proxy waits for a yes (`{NAME} logins list`)\n",
        visible(name)
    ))
}

#[derive(Serialize)]
struct Listing<'a> {
    format: u8,
    workspace: WorkspaceOf,
    waiting: Vec<Waiting>,
    digest: &'a str,
}

#[derive(Serialize)]
struct WorkspaceOf {
    root: String,
    id: Option<String>,
}

/// One login that waits, as `logins list --json` prints it (a contract:
/// the names are pinned). Every string the workspace or a device decides
/// is escaped as `text` is ([`visible`]: control and invisible characters
/// as `\u{..}`, a backslash doubled), so none can hide what it is.
#[derive(Serialize)]
struct Waiting {
    /// The host's id; none for a proxy login.
    #[serde(rename = "host")]
    host: Option<String>,
    /// The host's name, or the proxy login's secret.
    #[serde(rename = "name")]
    name: String,
    /// `ssh`, `telnet`, `serial` or `proxy`.
    #[serde(rename = "way")]
    way: &'static str,
    /// The profile whose login would go; none for a proxy login.
    #[serde(rename = "profile")]
    profile: Option<String>,
    /// The secret that would go to the proxy; none for a host's login.
    #[serde(rename = "proxy_login")]
    proxy_login: Option<String>,
    #[serde(rename = "jump_host")]
    jump_host: bool,
    /// Where it went before (or what it was when first seen); none: never.
    #[serde(rename = "was")]
    was: Option<Place>,
    #[serde(rename = "was_way")]
    was_way: Option<&'static str>,
    #[serde(rename = "was_profile")]
    was_profile: Option<String>,
    #[serde(rename = "was_sighted")]
    was_sighted: bool,
    #[serde(rename = "profile_changed")]
    profile_changed: bool,
    #[serde(rename = "now")]
    now: Place,
    /// What the app's card says, control and invisible characters as
    /// `\u{..}`.
    #[serde(rename = "text")]
    text: String,
}

#[derive(Serialize)]
struct Place {
    #[serde(rename = "address")]
    address: String,
    #[serde(rename = "port")]
    port: u16,
    #[serde(rename = "via")]
    via: Option<String>,
    #[serde(rename = "tls")]
    tls: bool,
}

impl Place {
    fn of(place: &LoginPlace) -> Self {
        Self {
            address: visible(&place.address),
            port: place.port,
            via: place.via.as_deref().map(visible),
            tls: place.tls,
        }
    }
}

fn way_name(way: LoginWay) -> &'static str {
    match way {
        LoginWay::Ssh => "ssh",
        LoginWay::Telnet => "telnet",
        LoginWay::Serial => "serial",
        LoginWay::Proxy => "proxy",
    }
}

impl Waiting {
    fn of(change: &AddressChange) -> Self {
        let proxy = change.way == LoginWay::Proxy;
        Self {
            host: (!proxy).then(|| visible(change.host.as_str())),
            name: visible(&change.name),
            way: way_name(change.way),
            profile: (!proxy).then(|| visible(&change.profile)),
            proxy_login: proxy.then(|| visible(&change.name)),
            jump_host: change.jump_host,
            was: change.was.as_ref().map(Place::of),
            was_way: change.was_way.map(way_name),
            was_profile: change.was_profile.as_deref().map(visible),
            was_sighted: change.was_sighted,
            profile_changed: change.profile_changed,
            now: Place::of(&change.now),
            text: visible(&change.to_string()),
        }
    }
}

#[derive(Serialize)]
struct SecretEntry {
    #[serde(rename = "name")]
    name: String,
    #[serde(rename = "proxy_login")]
    proxy_login: bool,
    /// The hosts that name it as their proxy login, and the proxy.
    #[serde(rename = "used_by")]
    used_by: Vec<ProxyUse>,
}

#[derive(Serialize)]
struct ProxyUse {
    #[serde(rename = "host")]
    host: String,
    #[serde(rename = "proxy")]
    proxy: String,
}

/// The terminal someone sits at, apart from standard input and output
/// (which may be redirected): what they approve is shown there, and their
/// answer read from there.
struct Terminal {
    input: BufReader<std::fs::File>,
    output: std::fs::File,
}

impl Terminal {
    /// The terminal, if someone can be asked on one.
    fn open() -> Option<Self> {
        if !has_terminal() || !seen_by_someone() {
            return None;
        }
        let (input, output) = Self::files()?;
        Some(Self {
            input: BufReader::new(input),
            output,
        })
    }

    #[cfg(windows)]
    fn files() -> Option<(std::fs::File, std::fs::File)> {
        let open = |name: &str| {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(name)
                .ok()
        };
        Some((open("CONIN$")?, open("CONOUT$")?))
    }

    #[cfg(not(windows))]
    fn files() -> Option<(std::fs::File, std::fs::File)> {
        let tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok()?;
        Some((tty.try_clone().ok()?, tty))
    }

    fn say(&mut self, text: &str) {
        write_console(&mut self.output, text);
    }

    /// Shows `prompt` and reads one line (at most 64 characters kept).
    fn ask(&mut self, prompt: &str) -> Result<String, Failure> {
        self.say(prompt);
        let mut line = String::new();
        std::io::Read::take(&mut self.input, 1024)
            .read_line(&mut line)
            .map_err(|error| Failure::Error(format!("cannot read the answer: {error}")))?;
        Ok(line.chars().take(64).collect())
    }
}

/// Writes `text` to the console as text (UTF-16, whatever its code page).
#[cfg(windows)]
fn write_console(output: &mut std::fs::File, text: &str) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::WriteConsoleW;
    let wide: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().collect();
    for (index, chunk) in wide.chunks(4096).enumerate() {
        let mut written = 0u32;
        // SAFETY: the handle is the open console's; the buffer and its
        // length are `chunk`'s.
        let done = unsafe {
            WriteConsoleW(
                output.as_raw_handle(),
                chunk.as_ptr().cast(),
                chunk.len() as u32,
                &mut written,
                std::ptr::null(),
            )
        };
        if done == 0 {
            // Not a console after all: the rest as bytes.
            let rest = String::from_utf16_lossy(&wide[index * 4096..]);
            let _ = output.write_all(rest.as_bytes());
            return;
        }
    }
}

#[cfg(not(windows))]
fn write_console(output: &mut std::fs::File, text: &str) {
    let _ = output.write_all(text.as_bytes());
    let _ = output.flush();
}
