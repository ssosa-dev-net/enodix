//! Editing a text file on the device (#167): the file is read through the
//! transfer engine into a scratch folder, shown as text, and written back
//! through the engine on Save.
//!
//! What the editor shows is the file's text with `\n` between lines; the
//! encoding (UTF-8 with or without a byte order mark, UTF-16 with one) and
//! the line ending the file had are kept in an [`EditFormat`] and put back
//! on Save, so a file is not changed beyond what was typed. Binary files,
//! text that is not valid in one of those encodings, and files over
//! [`EDIT_MAX_BYTES`] are refused, with the reason.
//!
//! Save writes under a temporary name and renames (the engine's own way, so
//! a failure leaves the old file as it was). A device that cannot rename,
//! and every SCP device, can only be written directly: Save says so
//! ([`EditOpened::notice`], [`SaveOutcome::DirectOnly`]) and a device that
//! offers a choice is asked first. Save also asks when the file changed on
//! the device since it was opened ([`SaveOutcome::Changed`]): by size and
//! modified time over SFTP, by reading it again over SCP, which cannot
//! stat.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{listed_name, remote_name, BrowseError, BrowserId, FileBrowsers};
use crate::files::sftp::{EntryKind, FileError};
use crate::files::transfer::{Outcome, Status, Transfer, TransferError, TransferWatch};
use crate::files::Protocol;

/// The largest file the editor opens, in bytes.
pub const EDIT_MAX_BYTES: u64 = 1024 * 1024;

/// How a file's bytes were written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextEncoding {
    Utf8,
    /// UTF-8 with a byte order mark.
    Utf8Bom,
    /// UTF-16, little endian, with a byte order mark.
    Utf16Le,
    /// UTF-16, big endian, with a byte order mark.
    Utf16Be,
}

impl TextEncoding {
    /// As the editor's status line says it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 with BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
        }
    }
}

/// The line ending a file used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    fn text(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}

/// What a file's text was written with, kept to write it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditFormat {
    pub encoding: TextEncoding,
    /// The commonest ending; a file with none uses `Lf`.
    pub line_ending: LineEnding,
    /// The file mixed endings: Save writes `line_ending` on every line.
    pub mixed: bool,
}

/// A file as it was on the device when it was opened, to tell whether it
/// changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileVersion {
    /// In bytes.
    pub size: u64,
    /// Seconds since 1970; `None` over SCP, or when the device does not say.
    pub modified: Option<u64>,
    /// SHA-256 of the bytes, in lower-case hex.
    pub sha256: String,
}

/// A file opened for editing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditOpened {
    /// The path on the device, as asked.
    pub path: String,
    pub name: String,
    /// The text, with `\n` between lines.
    pub text: String,
    pub format: EditFormat,
    pub version: FileVersion,
    /// What to say about writing it back, before the user saves: it can
    /// only be written directly (SCP), or the endings were mixed.
    pub notice: Option<String>,
}

/// What Save asks for beyond the text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveOptions {
    /// Write over a file that changed on the device since it was opened.
    pub overwrite: bool,
    /// Write the file directly, on a device that cannot rename.
    pub direct: bool,
}

/// What a Save came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SaveOutcome {
    /// Written. `note` says how, when that is worth saying (a direct
    /// write).
    Saved {
        version: FileVersion,
        note: Option<String>,
    },
    /// The file on the device is not the one that was opened: nothing was
    /// written. Save again with `overwrite` to replace it.
    Changed { reason: String },
    /// The device cannot rename, so the file can only be written directly,
    /// which a failure part-way would leave partly written: nothing was
    /// written. Save again with `direct` to write it.
    DirectOnly { reason: String },
}

/// Why a file was not opened or saved, in the app's words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("{path} is a {kind}, not a file: only files open in the editor")]
    NotAFile { path: String, kind: &'static str },
    #[error("{name} is {size} bytes: the editor opens files up to {limit} bytes ({} MiB)", .limit / 1024 / 1024)]
    TooLarge { name: String, size: u64, limit: u64 },
    #[error("{name} {reason}: it is not opened, so that its bytes are not changed")]
    NotText { name: String, reason: String },
    #[error("{0}")]
    File(#[from] FileError),
    /// The transfer that read or wrote the file failed: the device's
    /// words (permission denied, no space left) or the engine's.
    #[error("{0}")]
    Transfer(String),
    #[error("{0}")]
    Browse(#[from] BrowseError),
}

/// Reads `bytes` as text: `\n` between lines, and how it was written.
fn decode(name: &str, bytes: &[u8]) -> Result<(String, EditFormat), EditError> {
    let not_text = |reason: &str| EditError::NotText {
        name: name.to_owned(),
        reason: reason.to_owned(),
    };
    let (encoding, text) = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        (TextEncoding::Utf16Le, utf16(rest, u16::from_le_bytes))
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        (TextEncoding::Utf16Be, utf16(rest, u16::from_be_bytes))
    } else {
        if bytes.contains(&0) {
            return Err(not_text("is a binary file (it holds NUL bytes)"));
        }
        let (encoding, rest) = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            Some(rest) => (TextEncoding::Utf8Bom, rest),
            None => (TextEncoding::Utf8, bytes),
        };
        (encoding, std::str::from_utf8(rest).map(str::to_owned).ok())
    };
    let Some(text) = text else {
        return Err(not_text(match encoding {
            TextEncoding::Utf16Le | TextEncoding::Utf16Be => "is not valid UTF-16 text",
            _ => "is not valid UTF-8 text (it may be binary, or in another encoding)",
        }));
    };
    // Control characters other than those text uses mark a binary file
    // that happens to be valid UTF-8.
    let controls = text
        .chars()
        .filter(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0c' | '\x1b'))
        .count();
    if controls > 0 && controls * 100 > text.chars().count() {
        return Err(not_text(
            "looks like a binary file (it holds many control characters)",
        ));
    }
    let crlf = text.matches("\r\n").count();
    let cr = text.matches('\r').count() - crlf;
    let lf = text.matches('\n').count() - crlf;
    let kinds = [crlf, lf, cr].iter().filter(|count| **count > 0).count();
    let line_ending = if crlf >= lf && crlf >= cr && crlf > 0 {
        LineEnding::CrLf
    } else if lf >= cr {
        LineEnding::Lf
    } else {
        LineEnding::Cr
    };
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    Ok((
        text,
        EditFormat {
            encoding,
            line_ending,
            mixed: kinds > 1,
        },
    ))
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks(2)
        .map(|pair| unit([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

/// `text` (with `\n` between lines) as the bytes of a file written with
/// `format`.
fn encode(text: &str, format: &EditFormat) -> Vec<u8> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text = match format.line_ending {
        LineEnding::Lf => text,
        ending => text.replace('\n', ending.text()),
    };
    match format.encoding {
        TextEncoding::Utf8 => text.into_bytes(),
        TextEncoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        TextEncoding::Utf16Le => std::iter::once(0xFEFF)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect(),
        TextEncoding::Utf16Be => std::iter::once(0xFEFF)
            .chain(text.encode_utf16())
            .flat_map(u16::to_be_bytes)
            .collect(),
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn seconds(entry: &crate::files::sftp::RemoteEntry) -> Option<u64> {
    entry
        .modified
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|time| time.as_secs())
}

fn kind_name(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::File => "file",
        EntryKind::Folder => "folder",
        EntryKind::Link => "link",
        EntryKind::Other => "special file",
    }
}

/// How the editor's scratch folders are named: this, then a random id.
const SCRATCH_PREFIX: &str = "enodix-edit-";

/// How old a scratch folder must be before [`sweep_edit_scratch`] removes
/// it: a day, so that one an editor still uses is never taken.
pub const SCRATCH_KEPT: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Removes the editor's scratch folders (`enodix-edit-<id>`) in `folder`
/// last changed more than [`SCRATCH_KEPT`] before `now` (#359): a crash
/// between a download and the end of an edit leaves one, holding a
/// device's file. Run at start on the app's scratch folder and on the
/// system's temporary folder (where older versions made them). Nothing
/// else in `folder` is touched, and a link is never followed. Returns
/// how many were removed.
pub fn sweep_edit_scratch(folder: &Path, now: std::time::SystemTime) -> usize {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(rest) = name
            .to_str()
            .and_then(|name| name.strip_prefix(SCRATCH_PREFIX))
        else {
            continue;
        };
        if uuid::Uuid::parse_str(rest).is_err() {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        let old = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > SCRATCH_KEPT);
        if old && std::fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// A scratch folder for the file in transit, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(base: &Path) -> Result<Self, EditError> {
        let path = base.join(format!("{SCRATCH_PREFIX}{}", uuid::Uuid::new_v4()));
        // Only its owner reaches the file in transit: 0700 on Unix; on
        // Windows the base (the app's data folder, or the temp folder) is
        // already in the user's profile.
        let mut folder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder.recursive(true).create(&path).map_err(|error| {
            EditError::Transfer(format!("could not make a scratch folder: {error}"))
        })?;
        Ok(Self(path))
    }

    fn file(&self) -> PathBuf {
        self.0.join("content")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const DIRECT_NOTICE: &str = "this device offers SCP only, which cannot rename: Save writes the file directly, so a failure part-way would leave it partly written. It cannot be checked for changes except by reading it again";

impl FileBrowsers {
    /// Where the editor's scratch folders are made.
    fn scratch_base(&self) -> PathBuf {
        self.scratch.clone().unwrap_or_else(std::env::temp_dir)
    }

    /// Opens the file `remote` on the device for editing.
    pub async fn edit_open(&self, id: BrowserId, remote: &str) -> Result<EditOpened, EditError> {
        let name = listed_name(remote_name(remote))
            .map_err(|_| BrowseError::BadName {
                reason: "a path to a file on the device is needed".into(),
            })?
            .to_owned();
        let (_, link) = self.link(id)?;
        let entry = link.stat(remote).await?;
        if let Some(entry) = &entry {
            if entry.kind != EntryKind::File {
                return Err(EditError::NotAFile {
                    path: remote.to_owned(),
                    kind: kind_name(entry.kind),
                });
            }
            if let Some(size) = entry.size.filter(|size| *size > EDIT_MAX_BYTES) {
                return Err(EditError::TooLarge {
                    name,
                    size,
                    limit: EDIT_MAX_BYTES,
                });
            }
        }
        let bytes = self.read_remote(id, remote, &name).await?;
        let (text, format) = decode(&name, &bytes)?;
        let version = FileVersion {
            size: entry
                .as_ref()
                .and_then(|entry| entry.size)
                .unwrap_or(bytes.len() as u64),
            modified: entry.as_ref().and_then(seconds),
            sha256: sha256(&bytes),
        };
        let mut notices = Vec::new();
        if link.protocol() == Protocol::Scp {
            notices.push(format!("This {DIRECT_NOTICE}."));
        }
        if format.mixed {
            notices.push(
                "The file mixes line endings: Save writes the commonest one on every line."
                    .to_owned(),
            );
        }
        Ok(EditOpened {
            path: remote.to_owned(),
            name,
            text,
            format,
            version,
            notice: (!notices.is_empty()).then(|| notices.join(" ")),
        })
    }

    /// Writes `text` back to `remote`, the file opened as `opened`.
    pub async fn edit_save(
        &self,
        id: BrowserId,
        remote: &str,
        text: &str,
        format: &EditFormat,
        opened: &FileVersion,
        options: SaveOptions,
    ) -> Result<SaveOutcome, EditError> {
        let name = listed_name(remote_name(remote))
            .map_err(|_| BrowseError::BadName {
                reason: "a path to a file on the device is needed".into(),
            })?
            .to_owned();
        let (_, link) = self.link(id)?;
        if !options.overwrite {
            if let Some(reason) = self.changed_since(id, remote, &name, opened).await? {
                return Ok(SaveOutcome::Changed { reason });
            }
        }
        let bytes = encode(text, format);
        let scratch = Scratch::new(&self.scratch_base())?;
        std::fs::write(scratch.file(), &bytes).map_err(|error| {
            EditError::Transfer(format!("could not write the scratch file: {error}"))
        })?;
        let upload = Transfer::upload(scratch.file(), remote)
            .in_place(options.direct)
            .write_in_place(options.direct);
        let (_, watch) = self
            .add_with(id, vec![(name, upload)], false, false)?
            .remove(0);
        match watch.outcome().await {
            Outcome::Done(done) => {
                let modified = match link.stat(remote).await {
                    Ok(Some(entry)) => seconds(&entry),
                    _ => None,
                };
                Ok(SaveOutcome::Saved {
                    version: FileVersion {
                        size: bytes.len() as u64,
                        modified,
                        sha256: sha256(&bytes),
                    },
                    note: done.placed.note(),
                })
            }
            Outcome::Failed {
                error:
                    error @ (TransferError::OnlyInPlace { .. } | TransferError::NoRoomForCopy { .. }),
                ..
            } => Ok(SaveOutcome::DirectOnly {
                reason: error.to_string(),
            }),
            Outcome::Failed { error, .. } => Err(EditError::Transfer(error.to_string())),
            Outcome::Cancelled { .. } => Err(EditError::Transfer("the save was cancelled".into())),
        }
    }

    /// Why the file on the device is not the one opened as `opened`, when
    /// it is not. Over SFTP this is size and modified time (whole seconds):
    /// a change that keeps the size and lands in the same second as the
    /// open is missed.
    async fn changed_since(
        &self,
        id: BrowserId,
        remote: &str,
        name: &str,
        opened: &FileVersion,
    ) -> Result<Option<String>, EditError> {
        let (_, link) = self.link(id)?;
        match link.stat(remote).await {
            Ok(Some(entry)) => {
                if entry.size.is_some_and(|size| size != opened.size) {
                    return Ok(Some(format!(
                        "it is {} bytes on the device now and was {} bytes when you opened it",
                        entry.size.unwrap_or_default(),
                        opened.size
                    )));
                }
                // A version with no modified time (the stat after a save
                // failed, or the device does not say) is judged by size
                // alone, never called changed for want of one.
                if opened.modified.is_some() && seconds(&entry) != opened.modified {
                    return Ok(Some(
                        "its modified time on the device is not the one it had when you opened it"
                            .into(),
                    ));
                }
                Ok(None)
            }
            Ok(None) => match self.read_remote(id, remote, name).await {
                Ok(bytes) if sha256(&bytes) == opened.sha256 => Ok(None),
                Ok(_) => Ok(Some(
                    "its contents on the device are not the ones you opened".into(),
                )),
                Err(EditError::TooLarge { .. }) => Ok(Some(
                    "it is larger on the device now than the editor opens".into(),
                )),
                Err(error) => Err(error),
            },
            Err(FileError::NotFound { .. }) => Ok(Some("it is no longer on the device".into())),
            Err(error) => Err(error.into()),
        }
    }

    /// The bytes of `remote`, read through the engine into a scratch file;
    /// stopped as soon as it is known to be over [`EDIT_MAX_BYTES`].
    async fn read_remote(
        &self,
        id: BrowserId,
        remote: &str,
        name: &str,
    ) -> Result<Vec<u8>, EditError> {
        let scratch = Scratch::new(&self.scratch_base())?;
        let download = Transfer::download(remote, scratch.file());
        let (added, watch) = self
            .add_with(id, vec![(name.to_owned(), download)], false, false)?
            .remove(0);
        if let Some(size) = self.until_over_limit(added.id, &watch).await {
            let _ = watch.outcome().await;
            return Err(EditError::TooLarge {
                name: name.to_owned(),
                size,
                limit: EDIT_MAX_BYTES,
            });
        }
        match watch.outcome().await {
            Outcome::Done(_) => read_limited(&scratch.file(), name),
            Outcome::Failed { error, .. } => Err(EditError::Transfer(error.to_string())),
            Outcome::Cancelled { .. } => Err(EditError::Transfer("the read was cancelled".into())),
        }
    }

    /// Waits for the transfer to end, or to be known to hold more than the
    /// limit (then cancels it and says how much).
    async fn until_over_limit(
        &self,
        id: crate::files::TransferId,
        watch: &TransferWatch,
    ) -> Option<u64> {
        let mut watch = watch.clone();
        loop {
            match watch.status() {
                Status::Finished(_) => return None,
                Status::Running { done, total } => {
                    let size = total.unwrap_or(done);
                    if size > EDIT_MAX_BYTES {
                        self.cancel_transfer(id);
                        return Some(size);
                    }
                }
                _ => {}
            }
            watch.changed().await?;
        }
    }
}

fn read_limited(path: &Path, name: &str) -> Result<Vec<u8>, EditError> {
    let bytes = std::fs::read(path)
        .map_err(|error| EditError::Transfer(format!("could not read the file: {error}")))?;
    if bytes.len() as u64 > EDIT_MAX_BYTES {
        return Err(EditError::TooLarge {
            name: name.to_owned(),
            size: bytes.len() as u64,
            limit: EDIT_MAX_BYTES,
        });
    }
    Ok(bytes)
}
