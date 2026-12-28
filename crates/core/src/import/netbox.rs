//! NetBox and Nautobot sync (#145): the devices of an inventory system as host
//! files, one way.
//!
//! [`NetBoxQuery::fetch`] reads `/api/dcim/devices/` (every page, with the
//! token as the API takes it) and [`NetBoxSync::from_devices`] maps each device
//! to a [`Session`], which the planner every importer of session lists
//! shares then previews and writes (see [`super::sessions`]): the same
//! preview, the same refusal to write over a host that changed on disk since
//! it was loaded, the same report.
//!
//! The mapping: the site (Nautobot: the location) is the folder; the name is
//! the host's name; the primary IP address (else the primary IPv4, else IPv6;
//! without the prefix length) is the address; the manufacturer is the vendor,
//! the device type's model the model, the platform's slug the platform, the
//! role's slug the role id, the rack, its position, the serial number and the
//! description go to their fields; the tags' slugs are the tags; every custom
//! field with a value is a custom field (fields whose names say they hold a
//! secret are left out and reported). Each host also gets a custom field
//! (`netbox_id`, `nautobot_id`) with the device's id: it is how a later
//! sync finds the host again after it was renamed, moved or the device
//! changed site, and how it knows which hosts came from the system.
//!
//! The id is looked for in the whole workspace, so a synced host moved out
//! of the target folder is still found (and written where it is).
//!
//! When several hosts carry one id (a host file copied by hand keeps it),
//! which one is the device's cannot be known: the device fails, naming them,
//! and none is written (#534). Opening the workspace lists them too
//! ([`shared_ids`]).
//!
//! Each host the sync writes also records what it wrote (`netbox_sync`,
//! `nautobot_sync`: the text fields, tags and custom fields, by name). An
//! update clears what the last sync wrote and the system no longer gives
//! (a tag removed, a serial cleared), and keeps the tags and custom fields
//! the user added (#360). A device renamed in the system is reported
//! ([`NetBoxPreviewHost::rename`]); the host takes the new name only when the
//! caller asks ([`NetBoxApply::rename`]).
//!
//! The preview has a digest of what it would write
//! ([`NetBoxPreview::digest`]): [`NetBoxSync::apply`] with
//! [`NetBoxApply::expect_digest`] refuses when the system now answers
//! otherwise, so a scheduled apply writes only what was reviewed.
//!
//! Nothing is ever deleted. A host that carries the id of a device the
//! system no longer gave is only listed ([`NetBoxPreview::no_longer_in_netbox`]),
//! and an existing host is written over only when the caller asks to update
//! and only a host that carries the id of its device: a host a person wrote
//! with the same name is never replaced.
//!
//! The token is never part of what is kept, printed or returned: it goes only
//! into the request's `Authorization` header (marked sensitive) and error
//! texts are cleaned of it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Map, Value};
use thiserror::Error;
use url::Url;

use super::sessions::{Ambiguous, Session, SessionImport, SessionImportError, SessionPreviewHost};
use super::{
    cap_reason, is_secret_name, Budget, FieldValue, ImportReport, PreviewOutcome, ReportEntry,
    SyncClears, SyncMark, TooMuch, VALUE,
};
use crate::credentials::SecretValue;
use crate::names::{self, hidden};
use crate::platform::PlatformSource;
use crate::workspace::{CustomField, Folder, Host, HostId, Problem, Workspace};

use super::csv::HostField;
pub use crate::names::visible;

/// The devices asked for per page.
const PAGE_SIZE: usize = 100;
/// The most devices one sync reads, and the most pages (a server whose
/// paging never ends is stopped).
pub const MAX_DEVICES: usize = 200_000;
const MAX_PAGES: usize = 20_000;
/// The most bytes of one page.
const MAX_PAGE_BYTES: usize = 64 * 1024 * 1024;
/// The most bytes of all the pages of one sync.
pub const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;
/// How long one request may take.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Which system answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Flavor {
    NetBox,
    Nautobot,
}

impl Flavor {
    const ALL: [Self; 2] = [Self::NetBox, Self::Nautobot];

    /// The custom field holding the device's id.
    pub fn marker(self) -> &'static str {
        match self {
            Self::NetBox => "netbox_id",
            Self::Nautobot => "nautobot_id",
        }
    }

    /// The key of the host file that records what the sync wrote (#360).
    pub fn record(self) -> &'static str {
        match self {
            Self::NetBox => "netbox_sync",
            Self::Nautobot => "nautobot_sync",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::NetBox => "NetBox",
            Self::Nautobot => "Nautobot",
        }
    }
}

/// Why devices could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NetBoxError {
    #[error("{0} is not a web address")]
    NotAUrl(String),
    #[error("the address must be https (the token goes to it), not {0}; plain http is allowed only for this computer")]
    NotHttps(String),
    #[error("the token is empty")]
    EmptyToken,
    #[error("cannot read the certificate file {path}: {reason}")]
    CaFile { path: String, reason: String },
    #[error("{0}")]
    Request(String),
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Unreadable(String),
    #[error(
        "the system lists more than {MAX_DEVICES} devices: narrow it with --site, --role or --tag"
    )]
    TooMany,
}

/// What narrows the devices; each list is "any of" and the lists are "and".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetBoxFilters {
    /// Site slugs (Nautobot: location names or ids).
    pub sites: Vec<String>,
    /// Role slugs.
    pub roles: Vec<String>,
    /// Tag slugs.
    pub tags: Vec<String>,
    /// Statuses (`active`, `planned`, ...).
    pub statuses: Vec<String>,
}

/// Where the devices are and how to ask for them.
#[derive(Debug, Clone)]
pub struct NetBoxQuery {
    /// The system's address: its root, such as `https://netbox.example.com`.
    pub url: String,
    pub flavor: Flavor,
    pub filters: NetBoxFilters,
    /// A PEM file of certificates to trust besides the system's (for a
    /// private certificate authority). The certificate is always checked.
    pub ca_file: Option<PathBuf>,
    pub timeout: Duration,
    /// The most bytes of all the pages together (a larger answer is an
    /// error: narrow the query).
    pub max_total_bytes: usize,
}

impl NetBoxQuery {
    pub fn new(url: impl Into<String>, flavor: Flavor) -> Self {
        Self {
            url: url.into(),
            flavor,
            filters: NetBoxFilters::default(),
            ca_file: None,
            timeout: DEFAULT_TIMEOUT,
            max_total_bytes: MAX_TOTAL_BYTES,
        }
    }

    /// The system as a sync records it in its hosts (#360): the address
    /// without query, user or trailing slash (`https://netbox.example.com`).
    pub fn source(&self) -> String {
        let text = self.url.trim();
        match Url::parse(text) {
            Ok(url) => format!(
                "{}{}",
                url.origin().ascii_serialization(),
                url.path().trim_end_matches('/')
            ),
            Err(_) => text.trim_end_matches('/').to_string(),
        }
    }

    /// The addresses of the devices' list, with the filters, before paging:
    /// one for each tag, as the systems themselves give only the devices that
    /// have every tag asked for.
    fn devices_urls(&self) -> Result<Vec<Url>, NetBoxError> {
        let mut tags: Vec<Option<&str>> = Vec::new();
        for tag in &self.filters.tags {
            if !tags.contains(&Some(tag)) {
                tags.push(Some(tag));
            }
        }
        if tags.is_empty() {
            tags.push(None);
        }
        tags.into_iter().map(|tag| self.devices_url(tag)).collect()
    }

    fn devices_url(&self, with_tag: Option<&str>) -> Result<Url, NetBoxError> {
        let text = self.url.trim();
        let mut url = Url::parse(text).map_err(|_| NetBoxError::NotAUrl(text.to_string()))?;
        let allowed = match url.scheme() {
            "https" => true,
            "http" => crate::update::is_this_computer(&url),
            _ => false,
        };
        if !allowed {
            return Err(if matches!(url.scheme(), "http") {
                NetBoxError::NotHttps("http".into())
            } else if url.host().is_none() {
                NetBoxError::NotAUrl(text.to_string())
            } else {
                NetBoxError::NotHttps(url.scheme().to_string())
            });
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(NetBoxError::NotAUrl(
                "an address with a user name or password in it".into(),
            ));
        }
        url.set_query(None);
        url.set_fragment(None);
        let path = url.path().trim_end_matches('/').to_string();
        url.set_path(&format!("{path}/api/dcim/devices/"));
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("limit", &PAGE_SIZE.to_string());
            let (site, tag) = match self.flavor {
                Flavor::NetBox => ("site", "tag"),
                Flavor::Nautobot => ("location", "tags"),
            };
            for (name, values) in [
                (site, &self.filters.sites),
                ("role", &self.filters.roles),
                ("status", &self.filters.statuses),
            ] {
                for value in values {
                    query.append_pair(name, value);
                }
            }
            if let Some(value) = with_tag {
                query.append_pair(tag, value);
            }
            if self.flavor == Flavor::Nautobot {
                query.append_pair("depth", "1");
            }
        }
        Ok(url)
    }

    /// Every device the filters match, once, with what a host takes of it
    /// ([`slim`]). Reads page
    /// after page: only the position a page's `next` link names is used,
    /// never its host, so the token is sent to the address given and nowhere
    /// else (and a system behind a proxy that writes the wrong host in the
    /// links still pages).
    pub async fn fetch(&self, token: &SecretValue) -> Result<Vec<Value>, NetBoxError> {
        let urls = self.devices_urls()?;
        let several = urls.len() > 1;
        let mut urls = urls.into_iter();
        let mut first = urls.next().expect("one address at least");
        let secret = token.expose().trim();
        if secret.is_empty() {
            return Err(NetBoxError::EmptyToken);
        }
        crate::update::install_crypto_provider();
        let mut builder = reqwest::Client::builder()
            .timeout(self.timeout)
            .connect_timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none());
        if first.scheme() == "http" {
            // Only this computer: a proxy in the environment never sees the
            // token in clear.
            builder = builder.no_proxy();
        }
        if let Some(path) = &self.ca_file {
            let ca = |reason: String| NetBoxError::CaFile {
                path: path.display().to_string(),
                reason,
            };
            let pem = std::fs::read(path).map_err(|error| ca(super::read_reason(&error)))?;
            let certs = reqwest::Certificate::from_pem_bundle(&pem)
                .map_err(|error| ca(error.to_string()))?;
            if certs.is_empty() {
                return Err(ca("it holds no certificate".into()));
            }
            builder = builder.tls_certs_merge(certs);
        }
        let client = builder
            .build()
            .map_err(|error| NetBoxError::Request(format!("cannot start: {error}")))?;
        // NetBox's newer tokens (`nbt_<key>.<secret>`) are sent as a bearer
        // token; the others, and Nautobot's, as `Token`.
        let mut authorization = reqwest::header::HeaderValue::from_str(&if secret
            .starts_with("nbt_")
            && self.flavor == Flavor::NetBox
        {
            format!("Bearer {secret}")
        } else {
            format!("Token {secret}")
        })
        .map_err(|_| NetBoxError::Request("the token holds a character a header cannot".into()))?;
        authorization.set_sensitive(true);

        let name = self.flavor.name();
        let clean = |text: &str| text.replace(secret, "…");
        let mut devices: Vec<Value> = Vec::new();
        let mut total: usize = 0;
        let mut budget = Budget::default();
        let too_much = |reason: TooMuch| {
            NetBoxError::Unreadable(format!(
                "{name}'s answer is too large: {reason} with --site, --role or --tag"
            ))
        };
        let mut url = first.clone();
        let mut seen: HashSet<String> = HashSet::new();
        let mut pages = 0;
        loop {
            pages += 1;
            if pages > MAX_PAGES {
                return Err(NetBoxError::Unreadable(format!(
                    "{name} has more than {MAX_PAGES} pages of devices: narrow it with a filter"
                )));
            }
            if !seen.insert(url.query().unwrap_or_default().to_string()) {
                return Err(NetBoxError::Unreadable(format!(
                    "{name}'s paging does not advance (it gave the same page twice)"
                )));
            }
            let mut response = client
                .get(url.clone())
                .header(reqwest::header::AUTHORIZATION, authorization.clone())
                .header(reqwest::header::ACCEPT, "application/json")
                .send()
                .await
                .map_err(|error| {
                    NetBoxError::Request(clean(&format!(
                        "{name} could not be reached at {}: {}",
                        host_of(&url),
                        reason_of(error)
                    )))
                })?;
            let status = response.status();
            if !status.is_success() {
                let mut body = Vec::new();
                while let Ok(Some(chunk)) = response.chunk().await {
                    body.extend_from_slice(&chunk);
                    if body.len() > 4096 {
                        break;
                    }
                }
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_string);
                return Err(refused(name, status, location, &body, &clean));
            }
            if response
                .content_length()
                .is_some_and(|length| length > MAX_PAGE_BYTES as u64)
            {
                return Err(NetBoxError::Unreadable(format!(
                    "a page of {name} is larger than {} MiB",
                    MAX_PAGE_BYTES / 1024 / 1024
                )));
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|error| {
                NetBoxError::Request(clean(&format!(
                    "{name} stopped answering: {}",
                    reason_of(error)
                )))
            })? {
                if body.len() + chunk.len() > MAX_PAGE_BYTES {
                    return Err(NetBoxError::Unreadable(format!(
                        "a page of {name} is larger than {} MiB",
                        MAX_PAGE_BYTES / 1024 / 1024
                    )));
                }
                body.extend_from_slice(&chunk);
            }
            total += body.len();
            if total > self.max_total_bytes {
                return Err(NetBoxError::Unreadable(format!(
                    "{name} gave more than {} MiB of devices: narrow it with --site, --role or --tag",
                    (self.max_total_bytes / 1024 / 1024).max(1)
                )));
            }
            check_values(&body).map_err(too_much)?;
            let mut page: Value = serde_json::from_slice(&body).map_err(|_| {
                NetBoxError::Unreadable(format!(
                    "{name} did not answer with JSON: is {} the address of its API?",
                    host_of(&url)
                ))
            })?;
            let Some(Value::Array(results)) = page.get_mut("results").map(Value::take) else {
                return Err(NetBoxError::Unreadable(format!(
                    "{name}'s answer has no list of results: is {} the address of its API?",
                    host_of(&url)
                )));
            };
            let empty = results.is_empty();
            if devices.len() + results.len() > MAX_DEVICES {
                return Err(NetBoxError::TooMany);
            }
            for device in results {
                devices.push(slim(device, &mut budget).map_err(too_much)?);
            }
            let next = page.get("next").and_then(Value::as_str);
            match next {
                Some(next) if !empty => {
                    let next = Url::parse(next).map_err(|_| {
                        NetBoxError::Unreadable(format!(
                            "{name} gave a next page that is no address"
                        ))
                    })?;
                    url = first.clone();
                    url.set_query(next.query());
                }
                _ => match urls.next() {
                    Some(next) => {
                        first = next;
                        url = first.clone();
                        seen.clear();
                    }
                    None => break,
                },
            }
        }
        if several {
            // A device with two of the tags came twice.
            let mut ids = HashSet::new();
            devices.retain(|device| id_of(device).is_none_or(|id| ids.insert(id)));
        }
        Ok(devices)
    }
}

/// Refuses the text of a page whose values would take much more memory than
/// the text itself: one of two characters takes as much as a long one.
fn check_values(json: &[u8]) -> Result<(), TooMuch> {
    /// About what the smallest object takes.
    const OBJECT: usize = 640;
    let mut budget = Budget::default();
    for byte in json {
        match byte {
            b'{' => budget.take(OBJECT)?,
            b'[' | b',' => budget.take(VALUE)?,
            _ => {}
        }
    }
    Ok(())
}

/// What [`session_of`] reads of a device, each value as the text it takes of
/// it: all devices are kept until the last page is read. Tags and custom
/// fields, of any number, are counted in `budget`.
fn slim(device: Value, budget: &mut Budget) -> Result<Value, TooMuch> {
    let Value::Object(device) = device else {
        return Ok(Value::Null);
    };
    let text = |text: Option<String>| text.map_or(Value::Null, Value::String);
    let mut kept = Map::new();
    for (key, value) in device {
        let value = match key.as_str() {
            "id" | "name" | "serial" | "position" | "description" => match value {
                Value::Object(_) | Value::Array(_) => Value::Null,
                plain => plain,
            },
            "site" | "location" | "rack" => text(name_of(&value)),
            "role" | "device_role" => text(slug_of(&value)),
            "platform" => text(platform_text(&value)),
            "primary_ip" | "primary_ip4" | "primary_ip6" => {
                let address = text(ip_of(&value));
                Value::Object(Map::from_iter([("address".to_string(), address)]))
            }
            "device_type" => {
                let maker = text(value.get("manufacturer").and_then(name_of));
                let model = text(text_of(value.get("model")));
                Value::Object(Map::from_iter([
                    ("manufacturer".to_string(), maker),
                    ("model".to_string(), model),
                ]))
            }
            "tags" => {
                let mut tags = Vec::new();
                for tag in value.as_array().into_iter().flatten().filter_map(slug_of) {
                    budget.take(VALUE + tag.len())?;
                    tags.push(Value::String(tag));
                }
                Value::Array(tags)
            }
            "custom_fields" => {
                let mut fields = Map::new();
                for (key, value) in value.as_object().into_iter().flatten() {
                    if let Some(text) = custom_text(value) {
                        budget.take(VALUE + key.len() + text.len())?;
                        fields.insert(key.clone(), Value::String(text));
                    }
                }
                Value::Object(fields)
            }
            _ => continue,
        };
        kept.insert(key, value);
    }
    Ok(Value::Object(kept))
}

fn host_of(url: &Url) -> String {
    match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_string(),
        _ => url.to_string(),
    }
}

/// A transport error in words, with what usually causes it.
fn reason_of(error: reqwest::Error) -> String {
    let error = error.without_url();
    use std::error::Error as _;
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        text = format!("{text}: {inner}");
        source = inner.source();
    }
    let lower = text.to_lowercase();
    if lower.contains("certificate") || lower.contains("unknownissuer") || lower.contains("tls") {
        text.push_str(" (the certificate is always checked: if it is signed by your own authority, give its PEM file as the CA file)");
    }
    text
}

fn refused(
    name: &str,
    status: reqwest::StatusCode,
    location: Option<String>,
    body: &[u8],
    clean: &dyn Fn(&str) -> String,
) -> NetBoxError {
    let code = status.as_u16();
    let detail = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|value| match value {
            Value::Object(map) => map
                .get("detail")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| Some(Value::Object(map).to_string())),
            _ => None,
        })
        .unwrap_or_default();
    let detail = cap_reason(&visible(&clean(&detail)));
    let with = |text: String| {
        if detail.is_empty() {
            text
        } else {
            format!("{text} ({detail})")
        }
    };
    NetBoxError::Refused(match code {
        401 | 403 => with(format!(
            "{name} refused the token (HTTP {code}): check the secret's value and that the token may read devices"
        )),
        404 => format!(
            "{name} has no API at this address (HTTP 404): give the root of the site, such as https://netbox.example.com"
        ),
        400 => with(format!(
            "{name} did not accept the request (HTTP 400): a filter may name something it does not have"
        )),
        300..=399 => format!(
            "{name} redirects (HTTP {code}) to {}: use that address; the token is not sent on",
            location
                .as_deref()
                .map_or("another address".into(), |text| visible(&clean(text)))
        ),
        500..=599 => with(format!("{name} failed (HTTP {code}); try again later")),
        _ => with(format!("{name} answered HTTP {code}")),
    })
}

// --- Mapping ---------------------------------------------------------------

/// The text of a nested object: its name, else what it shows.
fn name_of(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(text) => text.as_str(),
        Value::Object(map) => ["name", "display", "label", "value"]
            .iter()
            .find_map(|key| map.get(*key).and_then(Value::as_str))?,
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// The slug of a nested object, else its name.
fn slug_of(value: &Value) -> Option<String> {
    value
        .get("slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(str::to_string)
        .or_else(|| name_of(value))
}

/// The slug of a platform, else its driver's name, else its own.
fn platform_text(platform: &Value) -> Option<String> {
    text_of(platform.get("slug"))
        .or_else(|| text_of(platform.get("network_driver")))
        .or_else(|| name_of(platform))
}

fn text_of(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn id_of(value: &Value) -> Option<String> {
    match value.get("id")? {
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// The address of an IP address object, without its prefix length.
fn ip_of(value: &Value) -> Option<String> {
    let text = text_of(value.get("address")).or_else(|| text_of(value.get("host")))?;
    let host = text.split('/').next().unwrap_or_default().trim();
    (!host.is_empty()).then(|| host.to_string())
}

fn position_of(value: &Value) -> Option<String> {
    let number = value.as_f64()?;
    Some(if number.fract() == 0.0 {
        format!("{}", number as i64)
    } else {
        number.to_string()
    })
}

/// A custom field's value as text: nothing for an empty one.
fn custom_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number.to_string()),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(custom_text).collect();
            (!parts.is_empty()).then(|| parts.join(", "))
        }
        Value::Object(_) => name_of(value),
    }
}

/// The platform a host gets for a NetBox slug. A definition of the
/// workspace's own that answers to it (by name or other name, `-` and `_`
/// told apart no more) keeps it: the slug as it is when it names that
/// definition exactly, else the definition's name. Otherwise the built-in
/// platform it names (`cisco-ios`, `arista-eos`, `juniper-junos`), else the
/// slug as it is.
fn platform_of(workspace: &Workspace, slug: &str) -> String {
    let flat = |text: &str| text.trim().to_lowercase().replace('-', "_");
    let wanted = flat(slug);
    let own: Vec<_> = workspace
        .platforms()
        .iter()
        .filter(|listed| listed.source == PlatformSource::Workspace)
        .map(|listed| &listed.definition)
        .collect();
    if own
        .iter()
        .any(|definition| definition.is_named(slug) || definition.answers_to(slug))
    {
        return slug.to_string();
    }
    if let Some(definition) = own.iter().find(|definition| {
        flat(&definition.name) == wanted
            || definition
                .other_names
                .iter()
                .any(|other| flat(other) == wanted)
    }) {
        return definition.name.clone();
    }
    crate::platform::BUILT_IN_PLATFORMS
        .iter()
        .find(|platform| {
            flat(platform.name) == wanted
                || platform
                    .other_names
                    .iter()
                    .any(|other| flat(other) == wanted)
        })
        .map_or_else(|| slug.to_string(), |platform| platform.name.to_string())
}

fn folder_name(name: &str) -> String {
    name.replace(['/', '\\'], "-")
}

fn field(field: HostField, value: Option<String>) -> Option<FieldValue> {
    value.map(|value| FieldValue { field, value })
}

/// The session one device gives.
fn session_of(flavor: Flavor, device: &Value, index: usize) -> Session {
    let id = id_of(device);
    let name = text_of(device.get("name"));
    let shown = name
        .clone()
        .unwrap_or_else(|| format!("device {}", id.as_deref().unwrap_or("?")));
    let mut session = Session {
        source: visible(&shown),
        line: Some(index + 1),
        name: shown.clone(),
        key: names::folded(&shown),
        ..Session::default()
    };
    let Some(id) = id else {
        session.unsupported = Some("the device has no id".into());
        return session;
    };
    if name.is_none() {
        session.unsupported = Some(format!("device {id} has no name in {}", flavor.name()));
    } else if name.as_deref().is_some_and(|name| name.chars().any(hidden)) {
        session.unsupported = Some(format!(
            "device {id}: the name {} holds control or invisible characters",
            visible(&shown)
        ));
    }
    if id.chars().any(hidden) {
        session.unsupported = Some(format!(
            "{}: the id {} holds control or invisible characters",
            visible(&shown),
            visible(&id)
        ));
        return session;
    }
    session.custom.push(CustomField::new(flavor.marker(), &id));
    session.owner = Some(format!("{} device {id}", flavor.name()));
    session.sync = Some(SyncMark {
        record: flavor.record().to_string(),
        source: None,
        ..SyncMark::default()
    });

    session.address = ["primary_ip", "primary_ip4", "primary_ip6"]
        .iter()
        .find_map(|key| device.get(*key).and_then(ip_of))
        .unwrap_or_default();
    if session.address.is_empty() && session.unsupported.is_none() {
        session.unsupported = Some(format!(
            "{shown} has no primary IP address in {}",
            flavor.name()
        ));
    }

    let place = match flavor {
        Flavor::NetBox => device.get("site"),
        Flavor::Nautobot => device.get("location").or_else(|| device.get("site")),
    }
    .and_then(name_of);
    if let Some(place) = place.as_deref().filter(|place| place.chars().any(hidden)) {
        // The site names the folder the host goes to: never guessed at.
        if session.unsupported.is_none() {
            session.unsupported = Some(format!(
                "{}: the site {} holds control or invisible characters",
                visible(&shown),
                visible(place)
            ));
        }
    }
    if session.address.chars().any(hidden) && session.unsupported.is_none() {
        session.unsupported = Some(format!(
            "{}: the address {} holds control or invisible characters",
            visible(&shown),
            visible(&session.address)
        ));
    }
    if let Some(place) = &place {
        session.folders = vec![folder_name(place)];
    }
    let device_type = device.get("device_type");
    let platform = device
        .get("platform")
        .filter(|value| !value.is_null())
        .and_then(platform_text);
    let role = device
        .get("role")
        .or_else(|| device.get("device_role"))
        .filter(|value| !value.is_null())
        .and_then(slug_of);
    session.fields = [
        field(
            HostField::Vendor,
            device_type
                .and_then(|kind| kind.get("manufacturer"))
                .and_then(name_of),
        ),
        field(HostField::Platform, platform),
        field(
            HostField::Model,
            device_type.and_then(|kind| text_of(kind.get("model"))),
        ),
        field(HostField::SerialNumber, text_of(device.get("serial"))),
        field(HostField::Site, place),
        field(
            HostField::Rack,
            device
                .get("rack")
                .filter(|value| !value.is_null())
                .and_then(name_of),
        ),
        field(
            HostField::RackUnit,
            device.get("position").and_then(position_of),
        ),
        field(HostField::Role, role),
        field(
            HostField::Description,
            super::sessions::description(
                device
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            )
            .map(|field| field.value),
        ),
    ]
    .into_iter()
    .flatten()
    .filter(|field| {
        // Every text from the server is screened as names, tags and custom
        // fields are (#360).
        let clean = !field.value.chars().any(hidden);
        if !clean {
            session.left_out.push(format!(
                "{} {}: it holds control or invisible characters, so it is not imported (the value here is kept)",
                field.field.key().replace('_', " "),
                visible(&field.value)
            ));
            if let Some(sync) = &mut session.sync {
                sync.held_fields.push(field.field.key().to_string());
            }
        }
        clean
    })
    .collect();

    if let Some(tags) = device.get("tags").and_then(Value::as_array) {
        let mut known = HashSet::new();
        for tag in tags.iter().filter_map(slug_of) {
            if tag.chars().any(hidden) {
                session.left_out.push(format!(
                    "tag {}: it holds control or invisible characters, so it is not imported",
                    visible(&tag)
                ));
            } else if known.insert(names::folded(&tag)) {
                session.tags.push(tag);
            }
        }
    }
    if let Some(custom) = device.get("custom_fields").and_then(Value::as_object) {
        for (key, value) in custom {
            let Some(text) = custom_text(value) else {
                continue;
            };
            if key.chars().any(hidden) || text.chars().any(hidden) {
                session.left_out.push(format!(
                    "custom field {}: its name or value holds control or invisible characters, so it is not imported (the value here is kept)",
                    visible(key)
                ));
                if let Some(sync) = &mut session.sync {
                    sync.held_custom.push(key.clone());
                }
            } else if is_secret_name(key) {
                session.left_out.push(format!(
                    "custom field {key}: its name says it holds a secret, so it is not imported"
                ));
            } else if key != flavor.marker() {
                session.custom.push(CustomField::new(key, text));
            }
        }
    }
    session
}

// --- One id in several hosts --------------------------------------------------

/// The most hosts [`shared_id`] names: a site copied over and over must not
/// make a reason of any length.
const SHARED_NAMED: usize = 5;

/// The device id among the custom fields of a host or a session, if any.
fn marker_of<'a>(custom: &'a [CustomField], marker: &str) -> Option<&'a str> {
    custom
        .iter()
        .find(|field| field.key == marker)
        .map(|field| field.value.as_str())
}

/// Says that `hosts` (two or more, in the order to name them) carry the id
/// `device`, and what to do.
fn shared_id(flavor: Flavor, device: &str, hosts: &[HostId]) -> String {
    let mut named: Vec<String> = hosts
        .iter()
        .take(SHARED_NAMED)
        .map(|id| format!("`{id}`"))
        .collect();
    if hosts.len() > SHARED_NAMED {
        named.push(format!("{} more", hosts.len() - SHARED_NAMED));
    }
    let last = named.pop().unwrap_or_default();
    format!(
        "`{}` {device} is in {} and {last}: remove it from {}",
        flavor.marker(),
        named.join(", "),
        if hosts.len() == 2 {
            "one of them"
        } else {
            "all but one of them"
        }
    )
}

/// What [`shared_ids`] goes by: the device `host` is in each system it was
/// synced from, with the system.
pub(crate) fn synced_as(host: &Host) -> Vec<(&str, String)> {
    let devices = Flavor::ALL.into_iter().map(|flavor| {
        let device = marker_of(&host.custom, flavor.marker())?;
        Some((device, host.synced_from(flavor.record())?))
    });
    // Which system's, by its place.
    devices.map(Option::unwrap_or_default).collect()
}

/// The hosts below `tree` that carry the id of one device of one system, a
/// problem for each such device: a sync writes none of them. Only hosts
/// whose record names the same system count: without one, equal ids can be
/// two systems' synced into two folders.
pub(crate) fn shared_ids(tree: &Folder) -> Vec<Problem> {
    fn walk<'a>(folder: &'a Folder, marker: &str, found: &mut HashMap<&'a str, Vec<&'a Host>>) {
        for host in &folder.hosts {
            if let Some(device) = marker_of(&host.custom, marker) {
                found.entry(device).or_default().push(host);
            }
        }
        for child in &folder.folders {
            walk(child, marker, found);
        }
    }
    let mut problems = Vec::new();
    for flavor in Flavor::ALL {
        let mut found = HashMap::new();
        walk(tree, flavor.marker(), &mut found);
        for (device, hosts) in found.into_iter().filter(|(_, hosts)| hosts.len() > 1) {
            let mut by_source: HashMap<String, Vec<HostId>> = HashMap::new();
            for host in hosts {
                if let Some(source) = host.synced_from(flavor.record()) {
                    by_source.entry(source).or_default().push(host.id.clone());
                }
            }
            for mut ids in by_source.into_values().filter(|ids| ids.len() > 1) {
                ids.sort();
                problems.push(Problem {
                    file: ids[0].to_string(),
                    message: shared_id(flavor, device, &ids),
                });
            }
        }
    }
    // The maps have no order, and a refresh compares the problems.
    problems.sort_by(|a, b| (&a.file, &a.message).cmp(&(&b.file, &b.message)));
    problems
}

// --- The sync ---------------------------------------------------------------

/// A host of the workspace that carries the id of a device the system no
/// longer gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingHost {
    pub id: HostId,
    pub name: String,
    /// The device's id it carries.
    pub device: String,
}

/// What would become of one device's host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetBoxPreviewHost {
    #[serde(flatten)]
    pub host: SessionPreviewHost,
    /// True when the host carries the id of its device: `apply --update`
    /// would write the device's values over it. False for an `exists` host
    /// that only has the same name (never touched) and for every host that
    /// is not `exists`.
    pub synced: bool,
    /// For a `synced` host whose device has another name in the system now:
    /// the names, and why the host cannot take the new one, if it cannot.
    /// The host keeps its name unless the caller asks to follow renames.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rename: Option<Rename>,
    /// The device's id in the system.
    pub device: Option<String>,
    /// For a `synced` host: what `apply --update` would clear on it (what
    /// the last sync wrote, the system no longer gives and nobody changed
    /// since). Shown whether or not the apply will update.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clears_on_update: Option<SyncClears>,
}

/// A device renamed in the system since its host was synced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rename {
    /// The host's name in the workspace.
    pub from: String,
    /// The device's name in the system.
    pub to: String,
    /// Why the host cannot take `to` (another host of its folder has that
    /// name); `None` when it can.
    pub refused: Option<String>,
}

impl std::ops::Deref for NetBoxPreviewHost {
    type Target = SessionPreviewHost;

    fn deref(&self) -> &SessionPreviewHost {
        &self.host
    }
}

/// What a sync would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetBoxPreview {
    /// One per device, in the order the system gave them.
    pub hosts: Vec<NetBoxPreviewHost>,
    /// What was left out of the devices that would be imported.
    pub skipped: Vec<ReportEntry>,
    /// The folders it would create, parents first.
    pub new_folders: Vec<String>,
    /// Hosts that came from the system and are not in what it gave now (the
    /// device is gone, or no longer matches the filters). Never touched.
    pub no_longer_in_netbox: Vec<MissingHost>,
    /// A digest of all of the above (SHA-256, hex): what an apply would
    /// write. [`NetBoxApply::expect_digest`] binds an apply to it.
    pub digest: String,
}

impl NetBoxPreview {
    /// The renames an apply with `options` leaves for later: the hosts
    /// whose device has another name in the system now, that could take
    /// it but keep their own because the apply does not follow renames
    /// (renames stay opt-in: `update` and `rename`). A rename the host
    /// cannot take ([`Rename::refused`]) is never in it: no switch makes
    /// it, and the preview says why.
    pub fn renames_not_followed(&self, options: &NetBoxApply) -> Vec<Rename> {
        if options.update && options.rename {
            return Vec::new();
        }
        self.hosts
            .iter()
            .filter_map(|host| host.rename.as_ref())
            .filter(|rename| rename.refused.is_none())
            .cloned()
            .collect()
    }
}

/// How [`NetBoxSync::apply`] writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetBoxApply {
    /// Also rewrite the hosts that carry the id of their device.
    pub update: bool,
    /// With `update`, a host whose device was renamed takes the new name
    /// (`name:` in its file; the file keeps its name), unless another host
    /// of its folder has it.
    pub rename: bool,
    /// The digest of the preview that was reviewed: when the preview made
    /// now has another, nothing is written.
    pub expect_digest: Option<String>,
}

/// Why an apply wrote nothing.
#[derive(Debug, Error)]
pub enum NetBoxApplyError {
    #[error(transparent)]
    Import(#[from] SessionImportError),
    #[error("what the system answers now is not what was previewed (digest {now}, not {expected}): preview again and review it")]
    DigestChanged { expected: String, now: String },
}

/// The devices of one system, mapped, and the folder they go to.
#[derive(Debug, Clone)]
pub struct NetBoxSync {
    pub flavor: Flavor,
    sessions: Vec<Session>,
    /// The workspace folder the sites' folders go into (empty: the root).
    pub target: String,
    /// The system the devices come from ([`NetBoxQuery::source`]), recorded
    /// in each host written. A host outside `target` is found by its device
    /// id only when it records this same system: another system's ids are
    /// not this one's. `None`: only the hosts of `target` are looked at.
    pub source: Option<String>,
}

impl NetBoxSync {
    /// Maps the devices `fetch` read.
    pub fn from_devices(flavor: Flavor, devices: &[Value], target: &str) -> Self {
        Self {
            flavor,
            sessions: devices
                .iter()
                .enumerate()
                .map(|(index, device)| session_of(flavor, device, index))
                .collect(),
            target: target.to_string(),
            source: None,
        }
    }

    /// The same, recording `source` ([`NetBoxQuery::source`]).
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// How many devices there are.
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// The hosts of the workspace that carry a device id: those of the
    /// target folder and below, then the others that record this sync's
    /// system. Each with that id and whether it is in the target folder.
    fn marked(&self, workspace: &Workspace) -> Vec<Marked> {
        let record = self.flavor.record();
        let walk_from = |folder: &Folder,
                         in_target: bool,
                         seen: &mut HashSet<HostId>,
                         found: &mut Vec<Marked>| {
            let source = self.source.as_deref();
            // In the target, a host of another system (by its record) is
            // not this one's; elsewhere, only this system's hosts are.
            let ours = |host: &Host| match (source, host.synced_from(record)) {
                (Some(source), Some(recorded)) => recorded == source,
                (None, _) | (_, None) => in_target,
            };
            walk(folder, self.flavor.marker(), in_target, &ours, seen, found);
        };
        fn walk(
            folder: &Folder,
            marker: &str,
            in_target: bool,
            ours: &dyn Fn(&Host) -> bool,
            seen: &mut HashSet<HostId>,
            found: &mut Vec<Marked>,
        ) {
            for host in &folder.hosts {
                if !ours(host) || seen.contains(&host.id) {
                    continue;
                }
                if let Some(device) = marker_of(&host.custom, marker) {
                    seen.insert(host.id.clone());
                    found.push(Marked {
                        device: device.to_string(),
                        id: host.id.clone(),
                        name: host.name.clone(),
                        in_target,
                    });
                }
            }
            for child in &folder.folders {
                walk(child, marker, in_target, ours, seen, found);
            }
        }
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        if let Some(folder) = workspace.folder(&self.target) {
            walk_from(folder, true, &mut seen, &mut found);
        }
        walk_from(workspace.tree(), false, &mut seen, &mut found);
        found
    }

    fn import(&self, workspace: &Workspace, rename: bool) -> (SessionImport, Vec<MissingHost>) {
        let marked = self.marked(workspace);
        let mut by_device: HashMap<&str, Vec<HostId>> = HashMap::new();
        for marked in &marked {
            by_device
                .entry(marked.device.as_str())
                .or_default()
                .push(marked.id.clone());
        }
        for hosts in by_device.values_mut() {
            hosts.sort();
        }
        let marker = self.flavor.marker();
        let mut platforms: HashMap<String, String> = HashMap::new();
        let mut renames = Renames::new(workspace);
        let mut present: HashSet<String> = HashSet::new();
        let mut sessions: Vec<Session> = self
            .sessions
            .iter()
            .map(|session| {
                let mut session = session.clone();
                if let Some(sync) = &mut session.sync {
                    sync.source.clone_from(&self.source);
                }
                for field in &mut session.fields {
                    if field.field == HostField::Platform {
                        let slug = std::mem::take(&mut field.value);
                        field.value = platforms
                            .entry(slug)
                            .or_insert_with_key(|slug| platform_of(workspace, slug))
                            .clone();
                    }
                }
                if let Some(device) = marker_of(&session.custom, marker).map(str::to_string) {
                    match by_device.get(device.as_str()).map(Vec::as_slice) {
                        None | Some([]) => {}
                        Some([id]) => session.existing = Some(id.clone()),
                        Some(hosts) => {
                            session.ambiguous = Some(Ambiguous {
                                hosts: hosts.to_vec(),
                                reason: shared_id(self.flavor, &device, hosts),
                            });
                        }
                    }
                    present.insert(device);
                }
                session.rename = rename
                    && renames
                        .of(&session)
                        .is_some_and(|rename| rename.refused.is_none());
                session
            })
            .collect();
        // The hosts a device already has are planned first: a device that has
        // only the same name as one of them must not take its place.
        sessions.sort_by_key(|session| session.existing.is_none());
        // Only the target folder's: a host elsewhere may be another sync's.
        let missing = marked
            .iter()
            .filter(|marked| marked.in_target && !present.contains(&marked.device))
            .map(|marked| MissingHost {
                id: marked.id.clone(),
                name: marked.name.clone(),
                device: marked.device.clone(),
            })
            .collect();
        (
            SessionImport {
                sessions,
                target: self.target.clone(),
                ..SessionImport::default()
            },
            missing,
        )
    }

    /// What a sync would do. Writes nothing.
    pub fn preview(&self, workspace: &Workspace) -> Result<NetBoxPreview, SessionImportError> {
        let (import, missing) = self.import(workspace, false);
        let preview = import.preview(workspace)?;
        let mut hosts = synced(workspace, self.flavor.marker(), &import, preview.hosts);
        hosts.sort_by_key(|host| host.line);
        let digest = digest_of(
            workspace,
            self.flavor,
            &self.target,
            &hosts,
            &preview.skipped,
            &preview.new_folders,
            &missing,
        );
        Ok(NetBoxPreview {
            hosts,
            skipped: preview.skipped,
            new_folders: preview.new_folders,
            no_longer_in_netbox: missing,
            digest,
        })
    }

    /// Writes the new hosts. With `update`, also the hosts that carry the id
    /// of their device take the system's values (as every import's replace:
    /// what the device gives, the rest kept; refused for a host edited on
    /// disk since the workspace was loaded). A host that only has the same
    /// name is never replaced, and nothing is ever deleted.
    pub fn run(
        &self,
        workspace: &mut Workspace,
        update: bool,
    ) -> Result<ImportReport, SessionImportError> {
        self.write(workspace, update, false)
    }

    /// As [`Self::run`], with the choices of `options`: renames followed on
    /// request, and nothing written when `expect_digest` is not the digest
    /// of the preview made now.
    pub fn apply(
        &self,
        workspace: &mut Workspace,
        options: &NetBoxApply,
    ) -> Result<ImportReport, NetBoxApplyError> {
        if let Some(expected) = &options.expect_digest {
            let now = self.preview(workspace)?.digest;
            if !now.eq_ignore_ascii_case(expected.trim()) {
                return Err(NetBoxApplyError::DigestChanged {
                    expected: expected.trim().to_string(),
                    now,
                });
            }
        }
        Ok(self.write(workspace, options.update, options.update && options.rename)?)
    }

    fn write(
        &self,
        workspace: &mut Workspace,
        update: bool,
        rename: bool,
    ) -> Result<ImportReport, SessionImportError> {
        let (import, _) = self.import(workspace, rename);
        let replace: Vec<HostId> = if update {
            // Only a row whose own device's host it is: a device with the
            // name of another device's host is not written over it.
            synced(
                workspace,
                self.flavor.marker(),
                &import,
                import.preview(workspace)?.hosts,
            )
            .into_iter()
            .filter(|host| host.synced)
            .filter_map(|host| match host.host.outcome {
                PreviewOutcome::Exists { id } => Some(id),
                _ => None,
            })
            .collect()
        } else {
            Vec::new()
        };
        import.run(workspace, &replace)
    }
}

/// A host of the workspace that carries a device id.
struct Marked {
    device: String,
    id: HostId,
    name: String,
    /// In the target folder or below.
    in_target: bool,
}

/// Pairs each previewed host with the session it came from (one per
/// session, in order): it is `synced` when it is the host its own device's
/// id found.
fn synced(
    workspace: &Workspace,
    marker: &str,
    import: &SessionImport,
    hosts: Vec<SessionPreviewHost>,
) -> Vec<NetBoxPreviewHost> {
    let mut renames = Renames::new(workspace);
    hosts
        .into_iter()
        .zip(&import.sessions)
        .map(|(host, session)| {
            let synced = matches!(
                (&host.outcome, &session.existing),
                (PreviewOutcome::Exists { id }, Some(existing)) if id == existing
            );
            let rename = synced.then(|| renames.of(session)).flatten();
            let clears_on_update = match (&host.outcome, &host.host) {
                (PreviewOutcome::Exists { id }, Some(imported)) if synced => workspace
                    .host(id)
                    .and_then(|current| {
                        crate::workspace::import::sync_clears(current, &super::values(imported))
                    })
                    .filter(|clears| !clears.is_empty()),
                _ => None,
            };
            let device = marker_of(&session.custom, marker).map(str::to_string);
            NetBoxPreviewHost {
                host,
                synced,
                rename,
                device,
                clears_on_update,
            }
        })
        .collect()
}

/// The hosts of each folder by the names a rename in it would clash with,
/// each folder's worked out once: 20 000 devices may be in one.
struct Renames<'a> {
    workspace: &'a Workspace,
    /// A folder's path → each name as names are compared → the hosts called
    /// so, or whose file is, in the folder's order.
    folders: HashMap<String, HashMap<String, Vec<&'a HostId>>>,
}

impl<'a> Renames<'a> {
    fn new(workspace: &'a Workspace) -> Self {
        Self {
            workspace,
            folders: HashMap::new(),
        }
    }

    /// The rename of the host a session already is, when the device's name
    /// is not the host's.
    fn of(&mut self, session: &Session) -> Option<Rename> {
        let id = session.existing.as_ref()?;
        let host = self.workspace.host(id)?;
        if host.name == session.name || session.unsupported.is_some() {
            return None;
        }
        let workspace = self.workspace;
        let called = self
            .folders
            .entry(id.folder().to_owned())
            .or_insert_with(|| {
                let mut called: HashMap<String, Vec<&HostId>> = HashMap::new();
                let folder = workspace.folder(id.folder());
                for host in folder.iter().flat_map(|folder| &folder.hosts) {
                    for name in [host.name.as_str(), host.id.stem()] {
                        called
                            .entry(names::folded(name))
                            .or_default()
                            .push(&host.id);
                    }
                }
                called
            });
        // Another host of the folder called so, or whose file is.
        let taken = called
            .get(&names::folded(&session.name))
            .and_then(|hosts| hosts.iter().find(|other| **other != id));
        Some(Rename {
            from: host.name.clone(),
            to: session.name.clone(),
            refused: taken
                .map(|other| format!("{} already has that name here", visible(other.as_str()))),
        })
    }
}

/// The digest of a preview: everything it shows, in an order that does not
/// depend on the order the system listed the devices in (by device id), and
/// the content of each host an update would write, so a host edited since
/// the preview changes it too.
fn digest_of(
    workspace: &Workspace,
    flavor: Flavor,
    target: &str,
    hosts: &[NetBoxPreviewHost],
    skipped: &[ReportEntry],
    new_folders: &[String],
    missing: &[MissingHost],
) -> String {
    use sha2::{Digest, Sha256};
    #[derive(Serialize)]
    struct Entry<'a> {
        device: Option<&'a str>,
        name: &'a str,
        source: &'a str,
        outcome: &'a PreviewOutcome,
        host: Option<&'a super::ImportedHost>,
        username: Option<&'a str>,
        synced: bool,
        rename: Option<&'a Rename>,
        clears_on_update: Option<&'a SyncClears>,
        content: Option<String>,
    }
    let mut entries: Vec<Entry<'_>> = hosts
        .iter()
        .map(|host| Entry {
            device: host.device.as_deref(),
            name: &host.name,
            source: &host.source,
            outcome: &host.outcome,
            host: host.host.host.as_ref(),
            username: host.username.as_deref(),
            synced: host.synced,
            rename: host.rename.as_ref(),
            clears_on_update: host.clears_on_update.as_ref(),
            content: match &host.outcome {
                PreviewOutcome::Exists { id } if host.synced => {
                    workspace.host(id).map(Host::content_hash)
                }
                _ => None,
            },
        })
        .collect();
    entries.sort_by(|a, b| (a.device, a.name).cmp(&(b.device, b.name)));
    let mut skipped: Vec<(&str, Option<&str>)> = skipped
        .iter()
        .map(|entry| (entry.name.as_str(), entry.reason.as_deref()))
        .collect();
    skipped.sort_unstable();
    let mut new_folders: Vec<&String> = new_folders.iter().collect();
    new_folders.sort_unstable();
    let text = serde_json::to_string(&(
        "enodix netbox digest 2",
        flavor,
        target,
        entries,
        skipped,
        new_folders,
        missing,
    ))
    .expect("a preview serialises");
    crate::logging::hex(Sha256::digest(text.as_bytes()))
}
