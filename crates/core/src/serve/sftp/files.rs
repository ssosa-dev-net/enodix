//! One SFTP session of the server (#137): what a device may do with the
//! served folder. Every path is a name inside the folder (`/` is the
//! folder), opened through `names`, which refuses what would leave it.
//! Fetching and listing are served; a new file is taken only if the user
//! allowed uploads; nothing is ever removed, renamed or changed.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use russh_sftp::protocol::{
    Attrs, Data, File as Entry, FileAttributes, Handle, Name, OpenFlags, Status, StatusCode,
};
use russh_sftp::server::StatusReply;

use super::super::names::{self, Look, NameRefusal, Upload};
use super::super::quota::Share;
use super::super::FREE_SPACE_MARGIN;
use super::{SftpOperation, SftpOutcome, Shared, Task, MAX_HANDLES};

/// Folders being listed at once on one connection (a listing is read
/// whole when the folder is opened).
pub const MAX_LISTINGS: usize = 2;

/// The most entries of one folder listed; past them the listing is cut.
pub const MAX_LISTED: usize = 5000;

/// The most bytes one read answers.
const MAX_READ: u32 = 64 * 1024;

/// Entries sent per answer to a listing.
const LISTING_BATCH: usize = 100;

/// The longest path taken.
const MAX_PATH: usize = 4096;

/// Refusals of one session logged; the rest are only refused.
const MAX_REFUSALS_LOGGED: u32 = 32;

/// What one connection holds open, across its SFTP sessions.
#[derive(Default)]
pub(super) struct Limits {
    handles: AtomicUsize,
    listings: AtomicUsize,
}

impl Limits {
    fn take(counter: &AtomicUsize, most: usize) -> bool {
        let mut held = counter.load(Ordering::Acquire);
        while held < most {
            match counter.compare_exchange(held, held + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(now) => held = now,
            }
        }
        false
    }

    fn give_back(counter: &AtomicUsize) {
        let mut held = counter.load(Ordering::Acquire);
        while held > 0 {
            match counter.compare_exchange(held, held - 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return,
                Err(now) => held = now,
            }
        }
    }
}

/// A file or folder a device has open.
enum Open {
    Read {
        file: Arc<Mutex<File>>,
        size: u64,
        /// What was read from it.
        sent: u64,
        log: u64,
    },
    Write {
        /// `None` only while a write is under way.
        upload: Option<Upload>,
        share: Share,
        /// The end of what was written.
        end: u64,
        log: u64,
    },
    Folder {
        look: Look,
        entries: VecDeque<(String, Look)>,
    },
}

/// One SFTP session.
pub(super) struct Files {
    shared: Arc<Shared>,
    peer: SocketAddr,
    limits: Arc<Limits>,
    open: HashMap<String, Open>,
    next: u64,
    refusals_logged: u32,
    /// Held while the task russh-sftp runs this session in does: the
    /// server's end waits for it (see `serve`).
    _task: Task,
}

impl Files {
    pub(super) fn new(
        shared: Arc<Shared>,
        peer: SocketAddr,
        limits: Arc<Limits>,
        task: Task,
    ) -> Self {
        Self {
            shared,
            peer,
            limits,
            _task: task,
            open: HashMap::new(),
            next: 1,
            refusals_logged: 0,
        }
    }

    /// Keeps `open` under a new handle (its place taken already).
    fn keep(&mut self, open: Open) -> String {
        let handle = self.next.to_string();
        self.next += 1;
        self.open.insert(handle.clone(), open);
        handle
    }

    /// Takes a place among the handles of the connection.
    fn take_handle(&self) -> Result<(), StatusReply> {
        if Limits::take(&self.limits.handles, MAX_HANDLES) {
            Ok(())
        } else {
            Err(StatusCode::Failure.with_message(format!(
                "too many files open at once ({MAX_HANDLES} at most)"
            )))
        }
    }

    /// Logs a refusal, the first [`MAX_REFUSALS_LOGGED`] of the session.
    fn refused(&mut self, operation: SftpOperation, path: &str, reason: String) {
        if self.refusals_logged >= MAX_REFUSALS_LOGGED {
            return;
        }
        self.refusals_logged += 1;
        self.shared
            .log(self.peer, operation, path, SftpOutcome::Refused { reason });
    }

    /// Refuses a change to the folder: nothing is ever removed, renamed
    /// or changed.
    fn no_change(&mut self, what: &str, path: &str) -> StatusReply {
        let reason = if self.shared.allow_write {
            format!("{what}: only new files are taken, nothing is changed or removed")
        } else {
            format!("{what}: the server is read only")
        };
        self.refused(SftpOperation::Other, path, reason.clone());
        StatusCode::PermissionDenied.with_message(reason)
    }

    async fn open_for_reading(&mut self, id: u32, path: String) -> Result<Handle, StatusReply> {
        let name = match inside(&path) {
            Ok(Some(name)) => name,
            Ok(None) => return Err(StatusCode::Failure.with_message("a folder, not a file")),
            Err(refusal) => return Err(self.refusal(SftpOperation::Fetch, &path, refusal)),
        };
        self.take_handle()?;
        let root = self.shared.root.clone();
        let opened = tokio::task::spawn_blocking(move || names::open_for_reading(&root, &name))
            .await
            .unwrap_or_else(|_| Err(NameRefusal::Io("the file could not be opened".into())));
        let (file, size) = match opened {
            Ok(opened) => opened,
            Err(refusal) => {
                Limits::give_back(&self.limits.handles);
                return Err(self.refusal(SftpOperation::Fetch, &path, refusal));
            }
        };
        let log = self.shared.log(
            self.peer,
            SftpOperation::Fetch,
            &path,
            SftpOutcome::InProgress { bytes: 0 },
        );
        let handle = self.keep(Open::Read {
            file: Arc::new(Mutex::new(file)),
            size,
            sent: 0,
            log,
        });
        Ok(Handle { id, handle })
    }

    async fn open_for_writing(
        &mut self,
        id: u32,
        path: String,
        flags: OpenFlags,
    ) -> Result<Handle, StatusReply> {
        if !self.shared.allow_write {
            let reason = "this server takes no uploads".to_string();
            self.refused(SftpOperation::Upload, &path, reason.clone());
            return Err(StatusCode::PermissionDenied.with_message(reason));
        }
        if flags.contains(OpenFlags::READ)
            || flags.contains(OpenFlags::APPEND)
            || !flags.contains(OpenFlags::CREATE)
        {
            let reason = "only new files are taken: a file is never changed, added to or read back"
                .to_string();
            self.refused(SftpOperation::Upload, &path, reason.clone());
            return Err(StatusCode::PermissionDenied.with_message(reason));
        }
        let name = match inside(&path) {
            Ok(Some(name)) => name,
            Ok(None) => return Err(StatusCode::Failure.with_message("a folder, not a file")),
            Err(refusal) => return Err(self.refusal(SftpOperation::Upload, &path, refusal)),
        };
        let Some(share) = self.shared.quota.take() else {
            let reason = format!(
                "the server took its {} uploads already",
                self.shared.quota.max_files
            );
            self.refused(SftpOperation::Upload, &path, reason.clone());
            return Err(StatusCode::Failure.with_message(reason));
        };
        self.take_handle()?;
        let root = self.shared.root.clone();
        let partials = self.shared.partials.clone();
        let needed = self
            .shared
            .max_upload
            .min(self.shared.quota.left())
            .saturating_add(FREE_SPACE_MARGIN);
        let begun = tokio::task::spawn_blocking(move || {
            names::begin_upload(&root, &name, needed, &partials)
        })
        .await
        .unwrap_or_else(|_| Err(NameRefusal::Io("the file could not be created".into())));
        let upload = match begun {
            Ok(upload) => upload,
            Err(refusal) => {
                Limits::give_back(&self.limits.handles);
                return Err(self.refusal(SftpOperation::Upload, &path, refusal));
            }
        };
        let log = self.shared.log(
            self.peer,
            SftpOperation::Upload,
            &path,
            SftpOutcome::InProgress { bytes: 0 },
        );
        let handle = self.keep(Open::Write {
            upload: Some(upload),
            share,
            end: 0,
            log,
        });
        Ok(Handle { id, handle })
    }

    /// Logs why `path` was refused (but a missing file asked about by a
    /// look); the answer to the device.
    fn refusal(
        &mut self,
        operation: SftpOperation,
        path: &str,
        refusal: NameRefusal,
    ) -> StatusReply {
        let reason = refusal.reason();
        if operation != SftpOperation::Other || refusal != NameRefusal::NotFound {
            self.refused(operation, path, reason.clone());
        }
        status_of(&refusal).with_message(reason)
    }

    /// An upload failed: its file is removed and the device told.
    fn fail_upload(&mut self, handle: &str, reason: String) -> StatusReply {
        if let Some(Open::Write { end, log, .. }) = self.open.remove(handle) {
            Limits::give_back(&self.limits.handles);
            self.shared.update(
                log,
                SftpOutcome::Failed {
                    reason: reason.clone(),
                    bytes: end,
                },
            );
        }
        StatusCode::Failure.with_message(reason)
    }

    /// What `path` is, for STAT and LSTAT (which are the same: no link is
    /// ever followed or shown).
    async fn look(&mut self, id: u32, path: String) -> Result<Attrs, StatusReply> {
        let name =
            inside(&path).map_err(|refusal| self.refusal(SftpOperation::Other, &path, refusal))?;
        let root = self.shared.root.clone();
        let looked = tokio::task::spawn_blocking(move || names::look(&root, name.as_deref()))
            .await
            .unwrap_or_else(|_| Err(NameRefusal::Io("it could not be looked at".into())));
        match looked {
            Ok(look) => Ok(Attrs {
                id,
                attrs: attributes(&look),
            }),
            Err(refusal) => Err(self.refusal(SftpOperation::Other, &path, refusal)),
        }
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        // The connection ended: what was open is closed; an upload not
        // closed is removed (by its drop).
        for (_, open) in self.open.drain() {
            Limits::give_back(&self.limits.handles);
            match open {
                Open::Read {
                    size, sent, log, ..
                } => self.shared.update(
                    log,
                    if sent >= size {
                        SftpOutcome::Sent { bytes: sent }
                    } else {
                        SftpOutcome::Failed {
                            reason: "the connection ended before the file was read whole".into(),
                            bytes: sent,
                        }
                    },
                ),
                Open::Write { end, log, .. } => self.shared.update(
                    log,
                    SftpOutcome::Failed {
                        reason: "the connection ended before the file was closed (removed)".into(),
                        bytes: end,
                    },
                ),
                Open::Folder { .. } => Limits::give_back(&self.limits.listings),
            }
        }
    }
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusReply;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported.into()
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        let writing = pflags.intersects(
            OpenFlags::WRITE | OpenFlags::APPEND | OpenFlags::CREATE | OpenFlags::TRUNCATE,
        );
        if writing {
            self.open_for_writing(id, filename, pflags).await
        } else {
            self.open_for_reading(id, filename).await
        }
    }

    async fn close(&mut self, id: u32, handle: String) -> Result<Status, Self::Error> {
        let Some(open) = self.open.remove(&handle) else {
            return Err(StatusCode::Failure.with_message("no such handle"));
        };
        Limits::give_back(&self.limits.handles);
        match open {
            Open::Read { sent, log, .. } => {
                self.shared.update(log, SftpOutcome::Sent { bytes: sent });
            }
            Open::Folder { .. } => Limits::give_back(&self.limits.listings),
            Open::Write {
                upload,
                mut share,
                end,
                log,
            } => {
                let Some(upload) = upload else {
                    return Err(StatusCode::Failure.with_message("the upload failed"));
                };
                let root = self.shared.root.clone();
                let finished = tokio::task::spawn_blocking(move || upload.finish(&root))
                    .await
                    .unwrap_or_else(|_| Err(NameRefusal::Io("the file could not be named".into())));
                match finished {
                    Ok(saved_as) => {
                        share.keep();
                        self.shared.update(
                            log,
                            SftpOutcome::Received {
                                bytes: end,
                                saved_as,
                            },
                        );
                    }
                    Err(refusal) => {
                        let reason = refusal.reason();
                        self.shared.update(
                            log,
                            SftpOutcome::Failed {
                                reason: reason.clone(),
                                bytes: end,
                            },
                        );
                        return Err(StatusCode::Failure.with_message(reason));
                    }
                }
            }
        }
        Ok(ok(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: String,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let Some(Open::Read { file, .. }) = self.open.get(&handle) else {
            return Err(StatusCode::Failure.with_message("not a file open for reading"));
        };
        let file = file.clone();
        let len = len.min(MAX_READ) as usize;
        let read = tokio::task::spawn_blocking(move || {
            let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
            file.seek(SeekFrom::Start(offset))?;
            read_up_to(&mut *file, len)
        })
        .await
        .unwrap_or_else(|_| Err(std::io::Error::other("the read failed")));
        let data = match read {
            Ok(data) => data,
            Err(error) => {
                return Err(StatusCode::Failure
                    .with_message(format!("the file could not be read: {error}")))
            }
        };
        if data.is_empty() {
            return Err(StatusCode::Eof.into());
        }
        if let Some(Open::Read { sent, log, .. }) = self.open.get_mut(&handle) {
            *sent = sent.saturating_add(data.len() as u64);
            let (sent, log) = (*sent, *log);
            self.shared
                .update(log, SftpOutcome::InProgress { bytes: sent });
        }
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: String,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        let max_upload = self.shared.max_upload;
        let max_total = self.shared.quota.max_bytes;
        let taken = match self.open.get_mut(&handle) {
            Some(Open::Write {
                upload, share, end, ..
            }) => match offset
                .checked_add(data.len() as u64)
                .filter(|last| *last <= max_upload)
            {
                None => Err(format!("too large: more than {max_upload} bytes")),
                Some(last) if last > *end && !share.grow(last - *end) => Err(format!(
                    "the server's total for uploads ({max_total} bytes) is reached"
                )),
                Some(last) => upload
                    .take()
                    .map(|writing| (writing, last))
                    .ok_or_else(|| "the upload failed".to_string()),
            },
            _ => return Err(StatusCode::Failure.with_message("not a file open for writing")),
        };
        let (mut writing, last) = match taken {
            Ok(taken) => taken,
            Err(reason) => return Err(self.fail_upload(&handle, reason)),
        };
        let written = tokio::task::spawn_blocking(move || {
            let written = writing.write_at(offset, &data);
            (writing, written)
        })
        .await;
        let Ok((writing, written)) = written else {
            return Err(self.fail_upload(&handle, "the file could not be written".into()));
        };
        if let Err(error) = written {
            drop(writing);
            return Err(
                self.fail_upload(&handle, format!("the file could not be written: {error}"))
            );
        }
        if let Some(Open::Write {
            upload, end, log, ..
        }) = self.open.get_mut(&handle)
        {
            *upload = Some(writing);
            *end = (*end).max(last);
            let (end, log) = (*end, *log);
            self.shared
                .update(log, SftpOutcome::InProgress { bytes: end });
        }
        Ok(ok(id))
    }

    async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        self.look(id, path).await
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        self.look(id, path).await
    }

    async fn fstat(&mut self, id: u32, handle: String) -> Result<Attrs, Self::Error> {
        let look = match self.open.get(&handle) {
            Some(Open::Read { file, .. }) => {
                let file = file.lock().unwrap_or_else(PoisonError::into_inner);
                let metadata = file
                    .metadata()
                    .map_err(|error| StatusCode::Failure.with_message(error.to_string()))?;
                Look {
                    folder: false,
                    size: metadata.len(),
                    modified: metadata.modified().ok(),
                }
            }
            Some(Open::Write { end, .. }) => Look {
                folder: false,
                size: *end,
                modified: None,
            },
            Some(Open::Folder { look, .. }) => look.clone(),
            None => return Err(StatusCode::Failure.with_message("no such handle")),
        };
        Ok(Attrs {
            id,
            attrs: attributes(&look),
        })
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
        let name =
            inside(&path).map_err(|refusal| self.refusal(SftpOperation::List, &path, refusal))?;
        if !Limits::take(&self.limits.listings, MAX_LISTINGS) {
            return Err(StatusCode::Failure.with_message(format!(
                "too many folders listed at once ({MAX_LISTINGS} at most)"
            )));
        }
        if let Err(refused) = self.take_handle() {
            Limits::give_back(&self.limits.listings);
            return Err(refused);
        }
        let root = self.shared.root.clone();
        let listed = tokio::task::spawn_blocking(move || {
            let look = names::look(&root, name.as_deref())?;
            if !look.folder {
                return Err(NameRefusal::NotFound);
            }
            names::list(&root, name.as_deref(), MAX_LISTED).map(|listing| (look, listing))
        })
        .await
        .unwrap_or_else(|_| Err(NameRefusal::Io("the folder could not be listed".into())));
        let (look, listing) = match listed {
            Ok(listed) => listed,
            Err(refusal) => {
                Limits::give_back(&self.limits.handles);
                Limits::give_back(&self.limits.listings);
                return Err(self.refusal(SftpOperation::List, &path, refusal));
            }
        };
        self.shared.log(
            self.peer,
            SftpOperation::List,
            &path,
            SftpOutcome::Listed {
                entries: listing.entries.len(),
                cut: listing.cut,
            },
        );
        let handle = self.keep(Open::Folder {
            look,
            entries: listing.entries.into(),
        });
        Ok(Handle { id, handle })
    }

    async fn readdir(&mut self, id: u32, handle: String) -> Result<Name, Self::Error> {
        let Some(Open::Folder { entries, .. }) = self.open.get_mut(&handle) else {
            return Err(StatusCode::Failure.with_message("not a folder being listed"));
        };
        if entries.is_empty() {
            return Err(StatusCode::Eof.into());
        }
        let count = entries.len().min(LISTING_BATCH);
        let files = entries
            .drain(..count)
            .map(|(name, look)| Entry::new(name, attributes(&look)))
            .collect();
        Ok(Name { id, files })
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        match real_path(&path) {
            Ok(real) => Ok(Name {
                id,
                files: vec![Entry::dummy(real)],
            }),
            Err(refusal) => Err(self.refusal(SftpOperation::Other, &path, refusal)),
        }
    }

    async fn setstat(
        &mut self,
        _id: u32,
        path: String,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        Err(self.no_change("changing a file's times or permissions", &path))
    }

    async fn fsetstat(
        &mut self,
        _id: u32,
        _handle: String,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        Err(self.no_change("changing a file's times or permissions", ""))
    }

    async fn remove(&mut self, _id: u32, filename: String) -> Result<Status, Self::Error> {
        Err(self.no_change("removing a file", &filename))
    }

    async fn mkdir(
        &mut self,
        _id: u32,
        path: String,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        Err(self.no_change("making a folder", &path))
    }

    async fn rmdir(&mut self, _id: u32, path: String) -> Result<Status, Self::Error> {
        Err(self.no_change("removing a folder", &path))
    }

    async fn rename(
        &mut self,
        _id: u32,
        oldpath: String,
        _newpath: String,
    ) -> Result<Status, Self::Error> {
        Err(self.no_change("renaming", &oldpath))
    }

    async fn readlink(&mut self, _id: u32, path: String) -> Result<Name, Self::Error> {
        self.refused(
            SftpOperation::Other,
            &path,
            "links are never followed or shown".into(),
        );
        Err(StatusCode::PermissionDenied.with_message("links are never followed or shown"))
    }

    async fn symlink(
        &mut self,
        _id: u32,
        linkpath: String,
        _targetpath: String,
    ) -> Result<Status, Self::Error> {
        Err(self.no_change("making a link", &linkpath))
    }
}

/// The name inside the folder a device's path stands for (`/` is the
/// folder; a path without `/` first is taken from it too): `None` for the
/// folder itself. `..` is left in, for `names` to refuse.
fn inside(path: &str) -> Result<Option<String>, NameRefusal> {
    if path.len() > MAX_PATH {
        return Err(NameRefusal::Invalid("too long"));
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    Ok((!parts.is_empty()).then(|| parts.join("/")))
}

/// A path made absolute in the folder's own terms, `..` taken back: what
/// `cd` shows. Refused if it would leave the folder.
fn real_path(path: &str) -> Result<String, NameRefusal> {
    if path.len() > MAX_PATH {
        return Err(NameRefusal::Invalid("too long"));
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(NameRefusal::Outside);
                }
            }
            part => parts.push(part),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

/// The status a refusal answers.
fn status_of(refusal: &NameRefusal) -> StatusCode {
    match refusal {
        NameRefusal::NotFound => StatusCode::NoSuchFile,
        NameRefusal::Invalid(_)
        | NameRefusal::Outside
        | NameRefusal::Link
        | NameRefusal::NotAFile
        | NameRefusal::HardLinked => StatusCode::PermissionDenied,
        NameRefusal::Taken | NameRefusal::NoSpace { .. } | NameRefusal::Io(_) => {
            StatusCode::Failure
        }
    }
}

/// A plain file's or folder's attributes, as SFTP gives them: size,
/// kind, modes and time; no owner.
fn attributes(look: &Look) -> FileAttributes {
    let mtime = look
        .modified
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|elapsed| u32::try_from(elapsed.as_secs()).unwrap_or(u32::MAX));
    let mut attributes = FileAttributes {
        size: Some(look.size),
        permissions: Some(if look.folder { 0o755 } else { 0o644 }),
        atime: mtime,
        mtime,
        ..Default::default()
    };
    if look.folder {
        attributes.set_dir(true);
    } else {
        attributes.set_regular(true);
    }
    attributes
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en-US".into(),
    }
}

/// Reads up to `size` bytes (fewer only at the end of the file).
fn read_up_to(file: &mut impl Read, size: usize) -> std::io::Result<Vec<u8>> {
    let mut data = vec![0u8; size];
    let mut filled = 0;
    while filled < size {
        match file.read(&mut data[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    data.truncate(filled);
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_a_name_inside_the_folder() {
        assert_eq!(inside("/"), Ok(None));
        assert_eq!(inside(""), Ok(None));
        assert_eq!(inside("."), Ok(None));
        assert_eq!(inside("/r1.cfg"), Ok(Some("r1.cfg".into())));
        assert_eq!(
            inside("//images/./ios.bin"),
            Ok(Some("images/ios.bin".into()))
        );
        // Left for `names` to refuse.
        assert_eq!(inside("/../secret"), Ok(Some("../secret".into())));
    }

    #[test]
    fn a_real_path_never_leaves_the_folder() {
        assert_eq!(real_path("."), Ok("/".into()));
        assert_eq!(real_path(""), Ok("/".into()));
        assert_eq!(real_path("/images/../r1.cfg"), Ok("/r1.cfg".into()));
        assert_eq!(real_path("images/./a/"), Ok("/images/a".into()));
        assert_eq!(real_path(".."), Err(NameRefusal::Outside));
        assert_eq!(real_path("/a/../../b"), Err(NameRefusal::Outside));
    }
}
