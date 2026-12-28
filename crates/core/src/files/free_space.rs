//! How much room a device has for a file, before one is sent to it (#686).
//!
//! Three ways, in order, and never a guess:
//!
//! - over SFTP, `statvfs@openssh.com`, where the device offers it (#167);
//! - the platform's `free_space_command` (`dir {folder}` on IOS and NX-OS),
//!   run on the device as a checksum command is (`super::verify`), and read
//!   by [`dir_listing::free_bytes`];
//! - else it is unknown, with why.
//!
//! The command is a platform definition's, sent out of sight: one from the
//! workspace runs only once it is approved on this computer. The folder is
//! put in bare, so one with a character the device's command line might read
//! as something else is not asked about at all.

use std::time::Duration;

use regex::Regex;

use super::dir_listing;
use super::sftp::EntryKind;
use super::transfer::{Link, LinkInner};
use super::verify::{error_line, run_over, safe_path};
use crate::approvals::Approvals;
use crate::platform::{self, ListedPlatform};

/// Where the folder goes in a free space command.
pub const FOLDER_PLACEHOLDER: &str = "{folder}";

/// How long the command may take: a folder's listing, on a slow flash.
const LIMIT: Duration = Duration::from_secs(120);

/// How long the device may stay silent.
const QUIET: Duration = Duration::from_secs(60);

/// How a host's device is asked for its free space when SFTP does not say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SpaceCheck {
    /// It cannot be asked: why.
    Unavailable(String),
    /// With this command.
    Command {
        /// The command, with [`FOLDER_PLACEHOLDER`] where the folder goes.
        template: String,
        /// The platform's pattern of lines in which the device reports an
        /// error.
        errors: Option<String>,
        /// The platform's pattern of lines that come before any answer.
        ignored: Option<String>,
    },
}

impl SpaceCheck {
    /// The one for a host on `listed`, its platform (if any). With
    /// `approvals`, a definition from the workspace that is not approved
    /// makes it unavailable.
    pub(crate) fn of(listed: Option<&ListedPlatform>, approvals: Option<&Approvals>) -> Self {
        let Some(listed) = listed else {
            return Self::Unavailable(
                "the host has no platform, so no free space command is known for it".into(),
            );
        };
        let definition = &listed.definition;
        let Some(template) = platform::free_space_command(definition, listed.source) else {
            return Self::Unavailable(format!(
                "the platform {} has no free space command",
                definition.name
            ));
        };
        if let Some(refused) = approvals
            .and_then(|approvals| approvals.command_refused(listed, "its free space command"))
        {
            return Self::Unavailable(refused);
        }
        let given = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
        Self::Command {
            template,
            errors: given(&definition.error_patterns),
            ignored: given(&definition.ignored_lines),
        }
    }

    /// The command as it is sent for the file `remote`, or why it is not.
    pub(crate) fn line(&self, remote: &str) -> Result<String, String> {
        match self {
            Self::Unavailable(reason) => Err(reason.clone()),
            Self::Command { template, .. } => {
                let folder = super::parent_folder(remote)
                    .ok_or_else(|| format!("{remote:?} names no folder on the device"))?;
                if dir_listing::elsewhere(remote) {
                    return Err(format!(
                        "{remote:?} is not on the device itself, so the device was not asked about it"
                    ));
                }
                if !safe_path(&folder) {
                    return Err(format!(
                        "the folder {folder:?} holds characters the device's command line cannot be trusted with, so it was not asked about"
                    ));
                }
                Ok(template.replace(FOLDER_PLACEHOLDER, &folder))
            }
        }
    }
}

/// What is known of the room for a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FreeSpace {
    /// The device said so over SFTP: the transfer looks at it too.
    OverSftp { free: u64 },
    /// Its command said so. `replaced` is the size of the file of that name
    /// that is there, whose room an SCP copy takes over (0: none, or not
    /// known).
    ByCommand { free: u64, replaced: u64 },
    /// It cannot be told: why.
    Unknown(String),
}

/// The room on the device `link` reaches for the file `remote`.
pub(crate) async fn free_space(link: &Link, remote: &str, how: &SpaceCheck) -> FreeSpace {
    let folder = super::parent_folder(remote).unwrap_or_else(|| ".".into());
    let sftp = match link.space(&folder).await {
        Ok(Some(space)) => return FreeSpace::OverSftp { free: space.free },
        Ok(None) => None,
        Err(error) => Some(error.to_string()),
    };
    let unknown = |reason: String| {
        FreeSpace::Unknown(match &sftp {
            Some(error) => format!("{error}; {reason}"),
            None => reason,
        })
    };
    let line = match how.line(remote) {
        Ok(line) => line,
        Err(reason) => return unknown(reason),
    };
    let SpaceCheck::Command {
        errors, ignored, ..
    } = how
    else {
        return unknown("it has no free space command".into());
    };
    let answer = match run_over(link, &line, LIMIT, QUIET).await {
        Ok(output) => output,
        Err(reason) => return unknown(format!("{line} could not be run: {reason}")),
    };
    if let Some(error) = error_line(&answer.text, errors.as_deref()) {
        return unknown(format!("the device answered {line} with an error: {error}"));
    }
    // Its end is what says the free space: not taken from what came before.
    if answer.cut {
        return unknown(format!("the answer to {line} was too long to read whole"));
    }
    let free = match dir_listing::free_bytes(&answer.text) {
        Ok(free) => free,
        Err(reason) => return unknown(format!("{reason} ({line})")),
    };
    // Over SFTP the new file is written beside the old one.
    let replaced = match &link.inner {
        LinkInner::Scp(_) => {
            let ignored = ignored.as_deref().and_then(|text| Regex::new(text).ok());
            size_there(&answer.text, ignored.as_ref(), remote)
        }
        LinkInner::Sftp { .. } => 0,
    };
    FreeSpace::ByCommand { free, replaced }
}

/// The size of the file `remote` in the listing `answer` of its folder: 0
/// if it is not there, or the listing is not understood whole.
fn size_there(answer: &str, ignored: Option<&Regex>, remote: &str) -> u64 {
    let name = remote.rsplit(['/', ':']).next().unwrap_or(remote);
    dir_listing::parse(answer, ignored)
        .ok()
        .and_then(|listing| {
            (listing.entries.into_iter())
                .find(|entry| entry.kind == EntryKind::File && entry.name == name)
        })
        .map_or(0, |entry| entry.size)
}
