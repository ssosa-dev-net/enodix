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
//! stat. The upload may wait behind others, so it looks itself when its turn
//! comes, and over SFTP once more just before it replaces the file (#525).
//! A device that would not give the file back over SCP is asked about too
//! ([`SaveOutcome::Unread`]), as it may be gone.
//!
//! A link stays a link (#594): Save replaces the file it leads to.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{listed_name, remote_name, BrowseError, BrowserId, FileBrowsers};
use crate::files::sftp::{EntryKind, FileError, RemoteEntry};
use crate::files::transfer::{
    Behind, Expected, Outcome, Status, Through, Transfer, TransferError, TransferWatch,
};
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

/// Why a file that was opened is another now, when it is gone.
pub(crate) const NO_LONGER_THERE: &str = "it is no longer on the device";

impl FileVersion {
    /// Why `now`, what the device says of the file, is not this version,
    /// when it is not: by size and modified time (whole seconds). A change
    /// that keeps the size and lands in the same second is missed.
    pub(crate) fn changed(&self, now: &RemoteEntry) -> Option<String> {
        if let Some(size) = now.size.filter(|size| *size != self.size) {
            return Some(self.other_size(size));
        }
        // A version with no modified time (the stat after a save failed, or
        // the device does not say) is judged by size alone, never called
        // changed for want of one.
        (self.modified.is_some() && seconds(now) != self.modified).then(|| {
            "its modified time on the device is not the one it had when you opened it".into()
        })
    }

    /// The words for a file that has `size` bytes now, and not this
    /// version's.
    pub(crate) fn other_size(&self, size: u64) -> String {
        format!(
            "it is {size} bytes on the device now and was {} bytes when you opened it",
            self.size
        )
    }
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
    /// Over SCP the device refused to give the file back, so whether it
    /// changed is not known: the device's words. Nothing was written. Save
    /// again with `overwrite` to write it all the same.
    Unread { reason: String },
    /// The device cannot rename, or does not say where the link leads that
    /// has the file's name, so the file can only be written directly, which a
    /// failure part-way would leave partly written: nothing was written. Save
    /// again with `direct` to write it.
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

fn seconds(entry: &RemoteEntry) -> Option<u64> {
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
            // Asked at once where the device can say, not after the
            // transfers the save waits for.
            let reason = match link.stat(remote).await {
                Ok(entry) => entry.and_then(|entry| opened.changed(&entry)),
                Err(FileError::NotFound { .. }) => Some(NO_LONGER_THERE.into()),
                Err(error) => return Err(error.into()),
            };
            if let Some(reason) = reason {
                return Ok(SaveOutcome::Changed { reason });
            }
        }
        // The copy is renamed over the name it is for: over a link's, that
        // would leave a plain file there and the linked file as it was.
        let behind = link.behind_link(remote).await?;
        let (target, through) = match &behind {
            Behind::File(target) => (target.as_str(), Some(Through::To(remote.to_owned()))),
            Behind::Unsaid if !options.direct => {
                return Ok(SaveOutcome::DirectOnly {
                    reason: format!(
                        "{remote} is a link, and the device does not say where it leads, so the file behind it could only be overwritten in place. Nothing was sent and the file is as it was"
                    ),
                })
            }
            Behind::Nothing => {
                return Err(EditError::Transfer(format!(
                    "{remote} is a link, and what it leads to is not there or the device does not let it be looked at. Nothing was sent"
                )))
            }
            Behind::NoLink => (remote, None),
            Behind::Unsaid => (remote, Some(Through::Itself)),
        };
        let bytes = encode(text, format);
        let scratch = Scratch::new(&self.scratch_base())?;
        std::fs::write(scratch.file(), &bytes).map_err(|error| {
            EditError::Transfer(format!("could not write the scratch file: {error}"))
        })?;
        let mut upload = Transfer::upload(scratch.file(), target)
            .in_place(options.direct)
            .write_in_place(options.direct)
            .through(through)
            .edited();
        if !options.overwrite {
            upload = upload.expecting(Expected::Opened(opened.clone()));
        }
        let (_, watch) = self
            .add_with(id, vec![(name, upload)], false, false)?
            .remove(0);
        match watch.outcome().await {
            Outcome::Done(done) => {
                let modified = match link.stat(target).await {
                    Ok(Some(entry)) => seconds(&entry),
                    _ => None,
                };
                Ok(SaveOutcome::Saved {
                    version: FileVersion {
                        size: bytes.len() as u64,
                        modified,
                        sha256: sha256(&bytes),
                    },
                    note: match behind {
                        Behind::Unsaid => Some(
                            "the device does not say where the link leads, so the file behind it was written in place"
                                .into(),
                        ),
                        _ => done.placed.note(),
                    },
                })
            }
            Outcome::Failed {
                error:
                    error @ (TransferError::OnlyInPlace { .. } | TransferError::NoRoomForCopy { .. }),
                ..
            } => Ok(SaveOutcome::DirectOnly {
                reason: error.to_string(),
            }),
            Outcome::Failed {
                error: TransferError::ChangedSinceOpened { reason },
                ..
            } => Ok(SaveOutcome::Changed { reason }),
            Outcome::Failed {
                error: TransferError::NotReadAgain { reason },
                ..
            } => Ok(SaveOutcome::Unread { reason }),
            Outcome::Failed { error, .. } => Err(EditError::Transfer(error.to_string())),
            Outcome::Cancelled { .. } => Err(EditError::Transfer("the save was cancelled".into())),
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
