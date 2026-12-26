//! The neighbour list (#684): what is connected to which port, as the
//! devices themselves tell from LLDP and CDP.
//!
//! A [`crate::job::JobStep::Neighbours`] job sends each host the `show`
//! commands [`questions`] has for its platform, and nothing else: they are
//! part of the app, so no workspace can change them. What a host answers is
//! read by [`read`] and kept by [`NeighbourStore`] outside the workspace, the
//! latest answer of each host. [`NeighbourList::of`] compares it with the
//! hosts as they are now: a device that surely is a host, one that may be
//! ([`Standing::Uncertain`], never offered as missing), and one that the
//! workspace does not have.
//!
//! **Nothing here changes the workspace but [`add`]**, which writes the new
//! hosts the user picked into the folder the user picked, as [`plan_add`]
//! showed them. A host that exists is never changed.
//!
//! The list can be refreshed by itself, if the user turned that on for this
//! computer ([`crate::preferences::Preferences::neighbour_refresh_hours`]).
//! That repeats what the user searched by hand, only where the way to the
//! host and what it is sent are still the same ([`crate::job::plan_refresh`]), so a
//! workspace changed by somebody else cannot send a login anywhere.
//!
//! What a device says of its neighbours is what those say of themselves, and
//! anybody on the wire can say anything. It is text to show: [`clean`] takes
//! out what would deceive the eye, and nothing is decided by it alone.

mod add;
mod compare;
mod read;
mod store;

use serde::{Deserialize, Serialize};

use crate::platform::PlatformDefinition;

pub use add::{add, plan_add, AddError, AddPlan, AddReport, AddedHost, NewHost, PlannedAdd};
pub use compare::{Device, Evidence, Likely, Link, ListedHost, NeighbourList, Standing};
pub(crate) use read::answers;
pub use read::read;
pub(crate) use store::Outcome;
pub use store::{Answered, FailedSearch, NeighbourError, NeighbourStore, SearchedHost, FOLDER};

/// What a step of this kind is called, for the user.
pub const NEIGHBOURS_TITLE: &str = "Find neighbours";
/// What the runs of the refresh are called.
pub const REFRESH_TITLE: &str = "Automatic neighbour refresh";
/// At most so many neighbours of one host are kept.
pub const MAX_NEIGHBOURS: usize = 4_000;
/// A text a neighbour says of itself is cut at so many characters.
const MAX_TEXT: usize = 255;
/// Its description, which often holds a whole banner.
const MAX_DESCRIPTION: usize = 600;

/// How a device heard of a neighbour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Discovery {
    Lldp,
    Cdp,
}

impl Discovery {
    pub fn name(self) -> &'static str {
        match self {
            Self::Lldp => "LLDP",
            Self::Cdp => "CDP",
        }
    }
}

/// One thing a device is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Question {
    pub about: Discovery,
    /// A command that only shows something.
    pub command: &'static str,
    pub(crate) answer: Format,
}

/// How an answer is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    /// IOS, IOS-XE and NX-OS: `show lldp neighbors detail`.
    CiscoLldp,
    /// The same: `show cdp neighbors detail`.
    CiscoCdp,
    EosJson,
    JunosJson,
    SrLinuxJson,
}

const fn lldp(command: &'static str, answer: Format) -> Question {
    Question {
        about: Discovery::Lldp,
        command,
        answer,
    }
}

const CISCO: &[Question] = &[
    lldp("show lldp neighbors detail", Format::CiscoLldp),
    Question {
        about: Discovery::Cdp,
        command: "show cdp neighbors detail",
        answer: Format::CiscoCdp,
    },
];

/// By the name of the built-in platform. NX-OS's is written from its
/// documentation and has not been checked on a device.
const PLATFORMS: &[(&str, &[Question])] = &[
    ("ios", CISCO),
    ("nxos", CISCO),
    (
        "eos",
        &[lldp("show lldp neighbors detail | json", Format::EosJson)],
    ),
    (
        "junos",
        &[lldp(
            "show lldp neighbors | display json",
            Format::JunosJson,
        )],
    ),
    (
        "srlinux",
        &[lldp(
            "info from state system lldp interface * neighbor * | as json",
            Format::SrLinuxJson,
        )],
    ),
];

/// What a host of `definition` is asked: that of the first built-in platform
/// it is called or answers to. `None`: the app does not know how to ask it.
pub fn questions(definition: &PlatformDefinition) -> Option<&'static [Question]> {
    PLATFORMS
        .iter()
        .find(|(name, _)| definition.is_named(name) || definition.answers_to(name))
        .map(|(_, questions)| *questions)
}

/// Why a host of `platform` cannot be asked.
pub(crate) fn cannot_ask(platform: &str) -> String {
    if crate::names::same_name(platform, "frr") {
        return "its platform is FRR, which has neither LLDP nor CDP of its own (a separate program does that beside it), so it cannot be asked for its neighbours".into();
    }
    format!("the app does not know how to ask its platform {platform} for its neighbours")
}

/// A neighbour of a device, as the device told of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Neighbour {
    /// The device's own port, as it writes it; empty if it does not say.
    pub local_port: String,
    pub heard: Vec<Discovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The neighbour's port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port_description: Option<String>,
    /// What LLDP knows a device by, mostly a MAC address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chassis: Option<String>,
    /// Its management addresses.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    /// The hardware (`cisco CSR1000V`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hardware: Option<String>,
    /// The software, mostly.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

/// `text` as one line that shows what it holds: no control character, none
/// that shows as nothing or turns the text around, no more than `most`
/// characters. `None` if nothing is left.
fn clean(text: &str, most: usize) -> Option<String> {
    let mut out = String::new();
    let mut count = 0;
    let shown = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !crate::platform::invisible(*c));
    for c in shown {
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        if count == most {
            out.push('…');
            break;
        }
        out.push(c);
        count += 1;
    }
    let out = out.trim_end();
    (!out.is_empty()).then(|| out.to_string())
}

/// `port` as two devices, or two commands of one, write the same port:
/// `Gi1`, `GigabitEthernet1` and `gigabitethernet1` are one. To compare
/// only.
pub(crate) fn port_key(port: &str) -> String {
    /// Long name, then its short forms.
    const KINDS: &[(&str, &[&str])] = &[
        ("ethernet", &["eth", "et"]),
        ("fastethernet", &["fa", "fas"]),
        ("gigabitethernet", &["gi", "gig"]),
        ("twogigabitethernet", &["tw"]),
        ("fivegigabitethernet", &["fi"]),
        ("tengigabitethernet", &["te", "ten"]),
        ("twentyfivegige", &["twe"]),
        ("fortygigabitethernet", &["fo", "for"]),
        ("fiftygige", &["fif"]),
        ("hundredgige", &["hu", "hun"]),
        ("management", &["ma", "mgmt"]),
        ("port-channel", &["po"]),
    ];
    let port: String = port
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let digits = port
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(port.len());
    let (kind, number) = port.split_at(digits);
    // Junos's `et-0/0/0` and `mgmt0` are names of their own.
    let long = KINDS
        .iter()
        .find(|(_, short)| short.contains(&kind))
        .map_or(kind, |(long, _)| *long);
    format!("{long}{number}")
}
