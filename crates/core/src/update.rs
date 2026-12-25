//! The update check: is a newer release out?
//!
//! Releases publish a manifest, `latest.json`, in the Tauri updater's static
//! format (`version`, `notes`, `pub_date`, `platforms`), plus our own `page`
//! (the release's web page). [`UpdateChecker`] fetches it with one GET and
//! compares versions. What the user is offered depends on how this copy was
//! deployed ([`InstallKind`]):
//!
//! - an installed copy offers to install ([`UpdateAction::Install`]); the
//!   shell installs only when the user says so, through the Tauri updater,
//!   which checks the download's signature against the release key, or
//!   against the spare key when that is what signed it ([`SpareKey`]);
//! - every other copy (the portable zip, marked by [`PORTABLE_MARKER`]; a
//!   program copied out of an installation; a development build) only
//!   notifies ([`UpdateAction::Notify`]) and never replaces itself.
//!
//! The checker remembers the last offer: [`UpdateChecker::installable`]
//! decides whether the shell may install it.
//!
//! The check is the only connection the app makes on its own, and
//! [`UpdateChecker::automatic`] makes none at all when the user turned it off
//! (`Preferences::check_for_updates`). [`UpdateChecker::check_now`] is a check
//! the user asked for. Nothing about the user or the machine is sent: the
//! request is a plain GET of the manifest's address.

use std::net::IpAddr;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use base64ct::{Base64, Encoding};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::{Host, Url};

use crate::policy::{self, Forbidden, UpdatePermit};
use crate::preferences::Preferences;
use crate::workspace::web_url;

/// The file that makes a copy portable: the release script puts it beside
/// the program in the portable zip.
pub const PORTABLE_MARKER: &str = "portable.txt";

/// The uninstaller the installer (Tauri's NSIS script) writes beside the
/// program: only a copy next to it counts as installed.
pub const INSTALLED_MARKER: &str = "uninstall.exe";

/// The file that marks a copy installed by a system package (the release
/// script puts it in the .deb's and .rpm's resource folder, not in the
/// AppImage's): the system's package manager updates such a copy.
pub const PACKAGE_MARKER: &str = "package.txt";

/// How long a check may take altogether.
pub const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_secs(15);

/// A manifest larger than this is refused (a real one is a few hundred bytes).
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;

/// How this copy of the app was deployed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallKind {
    /// Set up by the installer: updates can be installed.
    Installed,
    /// Installed by a system package (a .deb or an .rpm): updates are only
    /// announced, and come through the system's package manager.
    Package,
    /// Anything else (the portable zip and the AppImage first of all):
    /// updates are only announced, so that installing never adds a second
    /// copy.
    Portable,
}

impl InstallKind {
    /// Installed when the installer's uninstaller ([`INSTALLED_MARKER`]) is a
    /// file in `program_folder` (the folder holding the running program) and
    /// [`PORTABLE_MARKER`] is not; a package when [`PACKAGE_MARKER`] is a
    /// file in `resource_folder` (the folder of the bundle's resources);
    /// portable otherwise. Only Windows has an installer the app updates
    /// itself with: on other systems no copy is installed, so the update
    /// check only notifies there.
    pub fn detect(program_folder: &Path, resource_folder: &Path) -> Self {
        let has = |name: &str| program_folder.join(name).is_file();
        if cfg!(windows) && has(INSTALLED_MARKER) && !has(PORTABLE_MARKER) {
            Self::Installed
        } else if !has(PORTABLE_MARKER) && resource_folder.join(PACKAGE_MARKER).is_file() {
            Self::Package
        } else {
            Self::Portable
        }
    }
}

/// Why an address cannot be the release server's.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UpdateSourceError {
    #[error("this is not a web address")]
    NotAUrl,
    #[error("the release server must be reached over https, not {scheme}")]
    NotHttps { scheme: String },
}

/// The address of the release manifest: https, or plain http to this
/// computer only (tests, the smoke test's local server).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSource {
    url: Url,
}

impl UpdateSource {
    pub fn new(text: &str) -> Result<Self, UpdateSourceError> {
        let url = Url::parse(text.trim()).map_err(|_| UpdateSourceError::NotAUrl)?;
        let allowed = match url.scheme() {
            "https" => true,
            "http" => is_this_computer(&url),
            _ => false,
        };
        if !allowed {
            return Err(UpdateSourceError::NotHttps {
                scheme: url.scheme().to_string(),
            });
        }
        Ok(Self { url })
    }

    /// The release server to ask: `override_address` when it is one the
    /// release server may have (https, or plain http to this computer),
    /// else `built_in` (a release build's), else none. A bad override is
    /// ignored (#98): it never silences the check of a release build, and
    /// [`crate::launch::Launch`] warns of it.
    pub fn choose(override_address: Option<&str>, built_in: Option<&str>) -> Option<Self> {
        override_address
            .and_then(|text| Self::new(text).ok())
            .or_else(|| Self::new(built_in?).ok())
    }

    pub fn url(&self) -> &str {
        self.url.as_str()
    }
}

pub(crate) fn is_this_computer(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// The running version is not a version (`major.minor.patch`).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{version} is not a version: {reason}")]
pub struct VersionError {
    pub version: String,
    pub reason: String,
}

/// What the user may do about a newer release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateAction {
    /// Install it (when the user agrees).
    Install,
    /// Only tell the user: they download it themselves.
    Notify,
}

/// A newer release than the running one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateOffer {
    /// The release's version, without a leading `v`.
    pub version: String,
    /// The running version.
    pub current: String,
    pub notes: Option<String>,
    /// When it was published, as the manifest says (RFC 3339).
    pub published: Option<String>,
    /// The release's web page (http/https only; anything else is left out).
    pub page: Option<String>,
    pub action: UpdateAction,
}

impl UpdateOffer {
    /// Whether `version` (as another party spells it, `v` or not) is the
    /// version offered.
    pub fn is_version(&self, version: &str) -> bool {
        match (parse_version(version), parse_version(&self.version)) {
            (Ok(theirs), Ok(ours)) => theirs == ours,
            _ => false,
        }
    }
}

/// Why the shell may not install.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InstallRefused {
    #[error("no newer version has been found; check for updates first")]
    NothingOffered,
    #[error("this copy only announces updates: download the new version yourself")]
    NotifyOnly,
    #[error("this build cannot install updates (it was not made by the release script)")]
    NoUpdater,
    /// The organisation's policy (#176).
    #[error("{0}")]
    Forbidden(Forbidden),
}

/// Why a build's updater configuration may not install updates.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UpdaterConfigError {
    #[error("it names no release key (`pubkey`)")]
    NoReleaseKey,
    #[error(
        "it does not require the signature to name the version it was signed for \
         (`requireSignedVersion`), so an older signed release could be offered as a newer one"
    )]
    SignedVersionNotRequired,
    #[error("it allows installing an older version (`allowDowngrades`)")]
    DowngradesAllowed,
    #[error("it turns off a check of the download (`{0}`)")]
    Dangerous(&'static str),
    #[error("it gives `{0}` twice, under both of its names")]
    Twice(&'static str),
}

/// A setting of the updater plugin's, as the plugin reads it: under its
/// camelCase name or its kebab-case alias. Both at once the plugin refuses,
/// and so does this.
fn setting<'a>(
    config: &'a serde_json::Value,
    name: &'static str,
    alias: &'static str,
) -> Result<Option<&'a serde_json::Value>, UpdaterConfigError> {
    match (config.get(name), config.get(alias)) {
        (Some(_), Some(_)) => Err(UpdaterConfigError::Twice(name)),
        (one, other) => Ok(one.or(other)),
    }
}

/// Whether the updater's part of a build's configuration (the Tauri
/// updater plugin's, as `scripts/release.mjs` writes it) may install
/// updates: it names the release key; it requires the signature's
/// trusted comment, which the release key signs, to name the version the
/// release server announces (`requireSignedVersion`); it does not allow
/// downgrades; and it turns off none of the download's checks (the
/// plugin's `dangerous` settings: plain HTTP, any certificate, any host
/// name). Without `requireSignedVersion` the updater accepts a signature
/// that names no version, so the server could pair a higher version
/// number with an older signed installer. A build whose configuration does
/// not pass only announces updates.
pub fn updater_config_installs(config: &serde_json::Value) -> Result<(), UpdaterConfigError> {
    let yes = |value: Option<&serde_json::Value>| value == Some(&serde_json::Value::Bool(true));
    match config.get("pubkey").and_then(serde_json::Value::as_str) {
        Some(key) if !key.trim().is_empty() => {}
        _ => return Err(UpdaterConfigError::NoReleaseKey),
    }
    if !yes(setting(
        config,
        "requireSignedVersion",
        "require-signed-version",
    )?) {
        return Err(UpdaterConfigError::SignedVersionNotRequired);
    }
    if setting(config, "allowDowngrades", "allow-downgrades")?
        .is_some_and(|value| value != &serde_json::Value::Bool(false))
    {
        return Err(UpdaterConfigError::DowngradesAllowed);
    }
    for (name, alias) in [
        (
            "dangerousInsecureTransportProtocol",
            "dangerous-insecure-transport-protocol",
        ),
        (
            "dangerousAcceptInvalidCerts",
            "dangerous-accept-invalid-certs",
        ),
        (
            "dangerousAcceptInvalidHostnames",
            "dangerous-accept-invalid-hostnames",
        ),
    ] {
        if setting(config, name, alias)?
            .is_some_and(|value| value != &serde_json::Value::Bool(false))
        {
            return Err(UpdaterConfigError::Dangerous(name));
        }
    }
    Ok(())
}

/// The spare update key (#175): a second key that a build trusts, for the
/// day the release key is lost or leaks. The Tauri updater knows one key
/// and tries only that; the shell gives it this one instead for a release
/// that the spare key signed ([`SpareKey::signed`]). The updater then checks
/// the signature with it exactly as with the release key, version included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpareKey {
    /// The public key as the updater takes it (the `.pub` file's contents).
    pubkey: String,
    id: KeyId,
}

/// What a minisign key and its signatures name the key by. It is not a
/// proof of anything: it only says which key to check a signature with.
type KeyId = [u8; 8];

impl SpareKey {
    /// The spare key of a build whose updater configuration is `config`
    /// (`sparePubkey`, as `scripts/release.mjs` writes it). None if it has
    /// none, or one that is no key or is the release key again: the build
    /// then trusts the release key alone.
    pub fn of_config(config: &serde_json::Value) -> Option<Self> {
        let key = |name| config.get(name).and_then(serde_json::Value::as_str);
        let pubkey = key("sparePubkey")?.trim();
        // A key: the algorithm (2 bytes), its id (8) and the key (32).
        let id = minisign_key_id(pubkey, 42)?;
        let release = key("pubkey").and_then(|key| minisign_key_id(key.trim(), 42));
        (release != Some(id)).then(|| Self {
            pubkey: pubkey.to_owned(),
            id,
        })
    }

    /// The key, as the updater takes it.
    pub fn pubkey(&self) -> &str {
        &self.pubkey
    }

    /// Whether `signature` (a platform's in the release manifest) says that
    /// this key made it, so that it is the one to check it with. Anyone can
    /// write that: only the updater's check with this key proves it.
    pub fn signed(&self, signature: &str) -> bool {
        // A signature: the algorithm (2 bytes), the key's id (8), then 64.
        minisign_key_id(signature.trim(), 74) == Some(self.id)
    }
}

/// The key's id in a minisign file as Tauri wraps it (its lines in base64):
/// on the second line, in base64 again, `length` bytes long.
fn minisign_key_id(wrapped: &str, length: usize) -> Option<KeyId> {
    let text = String::from_utf8(Base64::decode_vec(wrapped).ok()?).ok()?;
    let line = Base64::decode_vec(text.lines().nth(1)?.trim()).ok()?;
    if line.len() != length {
        return None;
    }
    line.get(2..10)?.try_into().ok()
}

/// The outcome of a check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UpdateStatus {
    /// The automatic check is turned off: nothing was asked.
    Disabled,
    /// The organisation's policy allows no check (#176): nothing was asked.
    /// `reason` is a whole sentence.
    Forbidden {
        reason: String,
    },
    /// This build knows no release server (a development build).
    NotConfigured,
    UpToDate {
        current: String,
    },
    Available(UpdateOffer),
    /// The check did not work; the app goes on as before.
    Failed {
        reason: String,
    },
}

impl From<Forbidden> for UpdateStatus {
    fn from(forbidden: Forbidden) -> Self {
        Self::Forbidden {
            reason: forbidden.to_string(),
        }
    }
}

/// Checks the release server for a release newer than the running one, and
/// remembers what it offered.
#[derive(Debug)]
pub struct UpdateChecker {
    source: Option<UpdateSource>,
    current: semver::Version,
    kind: InstallKind,
    timeout: Duration,
    /// The newer release last found: replaced by each answer from the
    /// server, kept when a check fails.
    offer: Mutex<Option<UpdateOffer>>,
}

impl UpdateChecker {
    /// `source` is `None` for a build without a release server (then no
    /// check ever connects); `current_version` is the running version.
    pub fn new(
        source: Option<UpdateSource>,
        current_version: &str,
        kind: InstallKind,
    ) -> Result<Self, VersionError> {
        Ok(Self {
            source,
            current: parse_version(current_version).map_err(|reason| VersionError {
                version: current_version.to_string(),
                reason,
            })?,
            kind,
            timeout: DEFAULT_CHECK_TIMEOUT,
            offer: Mutex::new(None),
        })
    }

    /// The same checker, giving up after `timeout`.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn kind(&self) -> InstallKind {
        self.kind
    }

    pub fn source(&self) -> Option<&UpdateSource> {
        self.source.as_ref()
    }

    /// The running version.
    pub fn current_version(&self) -> String {
        self.current.to_string()
    }

    /// The offer the shell may install once the user agreed:
    /// `updater_present` says whether the build has the Tauri updater. The
    /// shell asks this before the updater's own request, so that a policy
    /// that came after the offer counts (#176).
    pub fn installable(&self, updater_present: bool) -> Result<UpdateOffer, InstallRefused> {
        policy::in_force()
            .updates()
            .map_err(InstallRefused::Forbidden)?;
        let offer = self
            .offer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or(InstallRefused::NothingOffered)?;
        if offer.action != UpdateAction::Install {
            return Err(InstallRefused::NotifyOnly);
        }
        if !updater_present {
            return Err(InstallRefused::NoUpdater);
        }
        Ok(offer)
    }

    /// The offer last made, if any (installable or not).
    pub fn offer(&self) -> Option<UpdateOffer> {
        self.offer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The check the app makes on its own (at start): none at all, and no
    /// connection, when the user turned it off, unless the policy requires
    /// it (#176).
    pub async fn automatic(&self, preferences: &Preferences) -> UpdateStatus {
        match policy::in_force().updates() {
            Err(forbidden) => forbidden.into(),
            Ok(permit) if permit.required || preferences.check_for_updates => {
                self.check(permit).await
            }
            Ok(_) => UpdateStatus::Disabled,
        }
    }

    /// A check the user asked for, whatever the preference; none when the
    /// policy forbids it (#176).
    pub async fn check_now(&self) -> UpdateStatus {
        match policy::in_force().updates() {
            Err(forbidden) => forbidden.into(),
            Ok(permit) => self.check(permit).await,
        }
    }

    async fn check(&self, permit: UpdatePermit) -> UpdateStatus {
        let Some(source) = &self.source else {
            return UpdateStatus::NotConfigured;
        };
        let status = match self
            .fetch(source, permit)
            .await
            .and_then(|body| self.status_from_manifest(&body))
        {
            Ok(status) => status,
            Err(reason) => return UpdateStatus::Failed { reason },
        };
        *self.offer.lock().unwrap_or_else(PoisonError::into_inner) = match &status {
            UpdateStatus::Available(offer) => Some(offer.clone()),
            _ => None,
        };
        status
    }

    async fn fetch(
        &self,
        source: &UpdateSource,
        _allowed: UpdatePermit,
    ) -> Result<Vec<u8>, String> {
        install_crypto_provider();
        let client = reqwest::Client::builder()
            .timeout(self.timeout)
            .connect_timeout(self.timeout)
            .build()
            .map_err(|error| format!("the update check could not start: {error}"))?;
        let unreachable =
            |error: reqwest::Error| format!("the release server could not be reached: {error}");
        let mut response = client
            .get(source.url.clone())
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(unreachable)?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("the release server answered {status}"));
        }
        let too_big = || format!("the release manifest is larger than {MAX_MANIFEST_BYTES} bytes");
        if response
            .content_length()
            .is_some_and(|length| length > MAX_MANIFEST_BYTES as u64)
        {
            return Err(too_big());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
            if body.len() + chunk.len() > MAX_MANIFEST_BYTES {
                return Err(too_big());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    fn status_from_manifest(&self, body: &[u8]) -> Result<UpdateStatus, String> {
        let manifest: Manifest = serde_json::from_slice(body)
            .map_err(|error| format!("the release manifest is not readable: {error}"))?;
        let latest = parse_version(&manifest.version).map_err(|reason| {
            format!(
                "the release manifest's version {} is not a version: {reason}",
                manifest.version
            )
        })?;
        if latest <= self.current {
            return Ok(UpdateStatus::UpToDate {
                current: self.current.to_string(),
            });
        }
        Ok(UpdateStatus::Available(UpdateOffer {
            version: latest.to_string(),
            current: self.current.to_string(),
            notes: manifest.notes.filter(|notes| !notes.trim().is_empty()),
            published: manifest.pub_date,
            page: manifest.page.and_then(|page| web_url(&page).ok()),
            action: match self.kind {
                InstallKind::Installed => UpdateAction::Install,
                InstallKind::Package | InstallKind::Portable => UpdateAction::Notify,
            },
        }))
    }
}

/// The parts of `latest.json` the check reads (the updater reads the rest).
#[derive(Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    page: Option<String>,
}

/// A semantic version, with or without a leading `v`.
fn parse_version(text: &str) -> Result<semver::Version, String> {
    let text = text.trim();
    let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
    semver::Version::parse(text).map_err(|error| error.to_string())
}

/// rustls needs a process-wide crypto provider; `ring`, as for SSH and the
/// Tauri updater (which installs the same one if it gets there first).
pub(crate) fn install_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}
