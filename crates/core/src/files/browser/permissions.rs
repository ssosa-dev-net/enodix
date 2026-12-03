//! A file's permissions on the device (#167): the mode it has now, with
//! its owner and group as the device says them, and a new mode set with
//! `setstat`. Only SFTP can: a device reached over SCP says so
//! ([`FileError::TransferOnly`]). The owner and group are shown, never
//! changed.

use serde::Serialize;

use super::{checked_name, join_path, BrowseError, BrowserId, FileBrowsers};
use crate::files::sftp::{permission_text, EntryKind, FileError};
use crate::files::Protocol;

/// The most a mode can hold: setuid, setgid, sticky and the nine bits.
const MODE_MAX: u32 = 0o7777;

/// What a device says of a file's permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    /// The mode's bits, `0..=0o7777` (the file type is left out).
    pub mode: u32,
    /// The nine bits as `ls` shows them: `rwxr-xr-x`.
    pub text: String,
    /// The mode in octal with four digits: `0644`.
    pub octal: String,
    /// The owner's name, or its number when the device says no name.
    pub owner: Option<String>,
    /// The group's name, or its number.
    pub group: Option<String>,
    pub kind: EntryKind,
}

impl FileBrowsers {
    /// The permissions of `name` in `folder` on the device. Over SCP: no
    /// SFTP, so no answer.
    pub async fn permissions(
        &self,
        id: BrowserId,
        folder: &str,
        name: &str,
    ) -> Result<Permissions, BrowseError> {
        let path = self.permissions_path(id, folder, name)?;
        self.read_permissions(id, &path).await
    }

    /// Sets the mode of `name` in `folder` to `mode` (`0..=0o7777`), then
    /// says what the device holds now. A device that refuses (permission
    /// denied, or a file system that cannot) says so, and nothing changes.
    pub async fn set_permissions(
        &self,
        id: BrowserId,
        folder: &str,
        name: &str,
        mode: u32,
    ) -> Result<Permissions, BrowseError> {
        if mode > MODE_MAX {
            return Err(BrowseError::BadMode {
                reason: "a mode is up to four octal digits (0 to 7777)".into(),
            });
        }
        let path = self.permissions_path(id, folder, name)?;
        self.browser(id)?.sftp.set_mode(&path, mode).await?;
        // The change is made by now: a failed read-back says so, and is not
        // taken for a failed change.
        self.read_permissions(id, &path)
            .await
            .map_err(|error| BrowseError::ChangedNotRead {
                reason: error.to_string(),
            })
    }

    /// The path of `name`, once the browser is known to speak SFTP.
    fn permissions_path(
        &self,
        id: BrowserId,
        folder: &str,
        name: &str,
    ) -> Result<String, BrowseError> {
        let name = checked_name(name)?;
        let (_, link) = self.link(id)?;
        if link.protocol() == Protocol::Scp {
            return Err(FileError::TransferOnly {
                action: "change permissions".into(),
            }
            .into());
        }
        Ok(join_path(folder, name))
    }

    async fn read_permissions(
        &self,
        id: BrowserId,
        path: &str,
    ) -> Result<Permissions, BrowseError> {
        let attributes = self.browser(id)?.sftp.attributes(path).await?;
        let mode = attributes
            .permissions
            .map(|mode| mode & MODE_MAX)
            .ok_or_else(|| FileError::Refused {
                action: format!("tell the permissions of {path}"),
                message: "it did not say them".into(),
            })?;
        let kind = match attributes.permissions.map(|mode| mode & 0o170_000) {
            Some(0o040_000) => EntryKind::Folder,
            Some(0o100_000) => EntryKind::File,
            Some(0o120_000) => EntryKind::Link,
            _ => EntryKind::Other,
        };
        let named = |name: Option<String>, number: Option<u32>| {
            name.filter(|name| !name.is_empty())
                .or_else(|| number.map(|number| number.to_string()))
        };
        Ok(Permissions {
            mode,
            text: permission_text(mode),
            octal: format!("{mode:04o}"),
            owner: named(attributes.user, attributes.uid),
            group: named(attributes.group, attributes.gid),
            kind,
        })
    }
}
