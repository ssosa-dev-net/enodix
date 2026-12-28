//! The test SSH server's SFTP side: a folder on disk served over the `sftp`
//! subsystem with `russh-sftp`'s server half, as a device's file system.
//!
//! Paths are absolute from the served folder, which is `/` and also where
//! the login lands ([`SFTP_HOME`]). Like OpenSSH's server with SFTP v3, a
//! listing includes `.` and `..`, and a refusal that has no code of its own
//! is a bare `Failure`: renaming onto an existing name, making a folder that
//! exists, deleting a folder that is not empty. Anything inside a folder
//! named [`SFTP_LOCKED`] is refused as permission denied.
//!
//! [`SftpQuirks`] make it misbehave as devices do, for the transfer
//! engine's tests: holding transfers mid-file (a device that stops
//! answering), keeping fewer bytes than were written, refusing removes (a
//! Junos read-only login).

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Status, StatusCode, Version,
};
use russh_sftp::server::StatusReply;
use tokio::sync::watch;

/// Where the login lands: the served folder.
pub const SFTP_HOME: &str = "/";

/// A folder name whose contents the server refuses (permission denied).
pub const SFTP_LOCKED: &str = "locked";

/// How the server answers a request for the `sftp` subsystem.
#[derive(Debug, Clone, Default)]
pub enum SftpMode {
    /// Refused (the default, as a device without SFTP that says so).
    #[default]
    Refuse,
    /// Accepted, then the channel is closed before SFTP's first reply; the
    /// connection stays.
    CloseAtOnce,
    /// As `CloseAtOnce`, and then the whole connection is closed: what
    /// IOS-XE really does (it ends the connection when a channel ends).
    CloseAndHangUp,
    /// Accepted, and nothing is ever said on the channel.
    Silent,
    /// This folder is served.
    Serve(PathBuf),
}

/// How the SFTP side misbehaves, shared by every session of a server.
pub struct SftpQuirks {
    /// Reads and writes from this offset on wait until released. SFTP's
    /// requests are answered one at a time, so everything after them
    /// waits too, as on a device that stopped answering.
    hold: watch::Sender<Option<u64>>,
    /// Writes past this many bytes of a file are acknowledged and dropped.
    keep_at_most: Mutex<Option<u64>>,
    /// Removing a file is refused as permission denied.
    refuse_remove: AtomicBool,
    /// Renames from this one on (counted from 1) fail, as a plain failure
    /// as OpenSSH answers; 0 is never.
    fail_renames_from: AtomicUsize,
    /// Only this rename (counted from 1) fails.
    fail_rename_at: AtomicUsize,
    /// How many renames were asked of the server.
    renames: AtomicUsize,
    /// A rename over an existing file replaces it (a device with the
    /// posix-rename extension), instead of failing as SFTP v3's does.
    rename_replaces: AtomicBool,
    /// Writes past this many bytes of a file fail, as on a full disk
    /// (SFTP v3 has no code for it: OpenSSH answers a plain failure).
    full_after: Mutex<Option<u64>>,
    /// Each read and write takes as long as its bytes need at this many
    /// bytes a second: a slow link that keeps answering.
    throttle: Mutex<Option<u64>>,
    /// The free and total bytes the server reports through the
    /// `statvfs@openssh.com` extension. `None` (the default) offers no
    /// extension, as a server that has none.
    space: Mutex<Option<(u64, u64)>>,
    /// Names each listing holds besides its real files,
    /// whatever they are (a hostile device's), with whether each is a
    /// folder.
    extra_entries: Mutex<Vec<(String, bool, u64)>>,
    /// Every listing goes on, after its real entries, with generated names
    /// in batches of this many: up to the count given, or without end
    /// (#349, a hostile device).
    generated: Mutex<Option<(usize, Option<u64>, usize)>>,
    /// The next listing answer (a NAME packet) goes out as another kind of
    /// packet: a device answering with something other than asked.
    mangle_next_listing: Arc<AtomicBool>,
    /// `stat` says files are this many bytes smaller than they are: a
    /// device that lies about a size.
    understate: Mutex<u64>,
    /// A `stat` or `lstat` of a file of this name is never answered, while
    /// every other request is (#359): a device that drops one request.
    never_answer: Mutex<Option<String>>,
    /// A file of this name is opened for writing, and another renamed to it, but
    /// neither is ever answered (#616): a device whose answer is lost.
    keep_quiet_about: Mutex<Option<String>>,
    /// A file of this name is opened for writing, and a folder of this name
    /// made, and then SFTP ends in place of the answer, the connection staying
    /// up (#616).
    quit_after: Mutex<Option<String>>,
    /// A folder of this name is made, and answered as if the connection were
    /// lost, though it is not (#616).
    claim_lost_at: Mutex<Option<String>>,
    /// A `stat` or `lstat` of a file of this name is answered this long
    /// after the answer is ready, while other answers go out meanwhile
    /// (#359): a device that answers one request late.
    answer_late: Mutex<Option<(String, Duration)>>,
    /// A folder of this name is opened for listing only after this long.
    list_late: Mutex<Option<(String, Duration)>>,
    /// The request ids whose answers go out late.
    late_ids: Mutex<Vec<u32>>,
    /// Listings give no times, while `stat` and `lstat` do (#359): a
    /// device that gives fewer attributes in a listing.
    listing_without_times: AtomicBool,
    /// Once this many more `stat`s of a file of this name are answered, it
    /// holds these bytes (#525): somebody changes it at that moment.
    change_after_stat: Mutex<Option<(String, usize, Vec<u8>)>>,
    /// `stat` gives a mode with no file type in it (#524): a device that
    /// does not say what is a folder.
    stat_without_type: AtomicBool,
    /// `realpath` only tidies the path up and follows no link (#594).
    realpath_keeps_links: AtomicBool,
    /// No file is made in the folder of this name (#639): one that belongs
    /// to somebody else.
    closed_folder: Mutex<Option<String>>,
}

impl Default for SftpQuirks {
    fn default() -> Self {
        Self {
            hold: watch::Sender::new(None),
            keep_at_most: Mutex::new(None),
            refuse_remove: AtomicBool::new(false),
            fail_renames_from: AtomicUsize::new(0),
            fail_rename_at: AtomicUsize::new(0),
            renames: AtomicUsize::new(0),
            rename_replaces: AtomicBool::new(false),
            full_after: Mutex::new(None),
            throttle: Mutex::new(None),
            space: Mutex::new(None),
            extra_entries: Mutex::new(Vec::new()),
            generated: Mutex::new(None),
            mangle_next_listing: Arc::new(AtomicBool::new(false)),
            understate: Mutex::new(0),
            never_answer: Mutex::new(None),
            keep_quiet_about: Mutex::new(None),
            quit_after: Mutex::new(None),
            claim_lost_at: Mutex::new(None),
            answer_late: Mutex::new(None),
            list_late: Mutex::new(None),
            late_ids: Mutex::new(Vec::new()),
            listing_without_times: AtomicBool::new(false),
            change_after_stat: Mutex::new(None),
            stat_without_type: AtomicBool::new(false),
            realpath_keeps_links: AtomicBool::new(false),
            closed_folder: Mutex::new(None),
        }
    }
}

impl SftpQuirks {
    /// From now on, reads and writes from `offset` on wait (and every
    /// request after them) until [`Self::release`].
    pub fn hold_from(&self, offset: u64) {
        self.hold.send_replace(Some(offset));
    }

    /// From now on a `stat` or `lstat` of a file called `name` is never
    /// answered; every other request still is.
    pub fn never_answer(&self, name: &str) {
        *self.never_answer.lock().unwrap() = Some(name.to_owned());
    }

    /// Whether a request about `path` goes unanswered.
    fn unanswered(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        self.never_answer.lock().unwrap().as_deref() == Some(name)
    }

    /// From now on a file called `name` is opened for writing, and another
    /// renamed to it, without the answer ever going out.
    pub fn keep_quiet_about(&self, name: &str) {
        *self.keep_quiet_about.lock().unwrap() = Some(name.to_owned());
    }

    /// SFTP ends once a file called `name` was opened for writing, or a folder
    /// called so was made.
    pub fn quit_after(&self, name: &str) {
        *self.quit_after.lock().unwrap() = Some(name.to_owned());
    }

    /// The answer to making a folder called `name` says that the connection is
    /// lost, and SFTP goes on.
    pub fn claim_lost_at(&self, name: &str) {
        *self.claim_lost_at.lock().unwrap() = Some(name.to_owned());
    }

    fn quits_after(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        self.quit_after.lock().unwrap().as_deref() == Some(name)
    }

    fn is_quiet_about(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        self.keep_quiet_about.lock().unwrap().as_deref() == Some(name)
    }

    /// From now on the answer to a `stat` or `lstat` of a file called
    /// `name` goes out `after` this long; the answers to other requests
    /// still go out meanwhile (the first that goes out after the delay
    /// takes it along).
    pub fn answer_late(&self, name: &str, after: Duration) {
        *self.answer_late.lock().unwrap() = Some((name.to_owned(), after));
    }

    /// From now on a folder called `name` is opened for listing only `after`
    /// this long, and nothing else is answered meanwhile.
    pub fn list_late(&self, name: &str, after: Duration) {
        *self.list_late.lock().unwrap() = Some((name.to_owned(), after));
    }

    /// How long to wait before the folder `path` is opened for listing.
    fn listing_delay(&self, path: &str) -> Option<Duration> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let late = self.list_late.lock().unwrap();
        late.as_ref()
            .filter(|(late, _)| late == name)
            .map(|(_, after)| *after)
    }

    /// From now on listings give no modification or access times.
    pub fn list_without_times(&self) {
        self.listing_without_times.store(true, Ordering::SeqCst);
    }

    /// From now on `stat` does not say what kind of entry it answers about.
    pub fn stat_without_type(&self) {
        self.stat_without_type.store(true, Ordering::SeqCst);
    }

    /// From now on `realpath` does not say where a link leads.
    pub fn realpath_keeps_links(&self) {
        self.realpath_keeps_links.store(true, Ordering::SeqCst);
    }

    /// No file is made in the folder called `name`; the files that are there
    /// are written.
    pub fn close_folder(&self, name: &str) {
        *self.closed_folder.lock().unwrap() = Some(name.to_owned());
    }

    /// The file called `name` is changed to hold `contents` right after its
    /// `n`th `stat` from now on (the first is 1), which still answers what
    /// it was.
    pub fn change_after_stat(&self, name: &str, n: usize, contents: &[u8]) {
        *self.change_after_stat.lock().unwrap() = Some((name.to_owned(), n, contents.to_vec()));
    }

    /// `file` was looked at: changes it when that was the `stat` asked for.
    fn looked_at(&self, file: &Path) {
        let mut change = self.change_after_stat.lock().unwrap();
        let Some((name, left, _)) = change.as_mut() else {
            return;
        };
        if file.file_name() != Some(name.as_ref()) {
            return;
        }
        *left -= 1;
        if *left == 0 {
            let (_, _, contents) = change.take().unwrap();
            fs::write(file, contents).unwrap();
        }
    }

    /// Notes request `id`, about `path`, for a late answer when it is due one.
    fn note_late(&self, id: u32, path: &str) {
        let name = path.rsplit('/').next().unwrap_or(path);
        let late = self.answer_late.lock().unwrap();
        if late.as_ref().is_some_and(|(late, _)| late == name) {
            self.late_ids.lock().unwrap().push(id);
        }
    }

    /// How late the answer to request `id` goes out, if it is held.
    fn take_late(&self, id: u32) -> Option<Duration> {
        let mut ids = self.late_ids.lock().unwrap();
        let at = ids.iter().position(|held| *held == id)?;
        ids.remove(at);
        self.answer_late
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, after)| *after)
    }

    /// Lets held reads and writes go on.
    pub fn release(&self) {
        self.hold.send_replace(None);
    }

    /// From now on `stat` reports every file `bytes` smaller than it is.
    pub fn understate_sizes(&self, bytes: u64) {
        *self.understate.lock().unwrap() = bytes;
    }

    pub fn keep_at_most(&self, bytes: u64) {
        *self.keep_at_most.lock().unwrap() = Some(bytes);
    }

    pub fn refuse_remove(&self) {
        self.refuse_remove.store(true, Ordering::SeqCst);
    }

    /// Removing works again.
    pub fn remove_again(&self) {
        self.refuse_remove.store(false, Ordering::SeqCst);
    }

    /// Every rename fails: a device that cannot rename.
    pub fn refuse_rename(&self) {
        self.fail_renames_from(1);
    }

    /// Only the `n`th rename asked of the server from now on fails (the
    /// first is 1).
    pub fn fail_rename_at(&self, n: usize) {
        let asked = self.renames.load(Ordering::SeqCst);
        self.fail_rename_at.store(asked + n, Ordering::SeqCst);
    }

    /// The `n`th rename asked of the server from now on, and every one
    /// after it, fails (the first is 1).
    pub fn fail_renames_from(&self, n: usize) {
        let asked = self.renames.load(Ordering::SeqCst);
        self.fail_renames_from.store(asked + n, Ordering::SeqCst);
    }

    pub fn rename_replaces(&self) {
        self.rename_replaces.store(true, Ordering::SeqCst);
    }

    /// From now on, a write that would take a file past `bytes` fails: the
    /// device's disk is full.
    pub fn full_after(&self, bytes: u64) {
        *self.full_after.lock().unwrap() = Some(bytes);
    }

    /// The server offers `statvfs@openssh.com` and reports this much free
    /// and in all, whatever the folder (read when a session starts).
    pub fn report_space(&self, free: u64, total: u64) {
        *self.space.lock().unwrap() = Some((free, total));
    }

    /// Every listing also holds an entry called `name`
    /// (a file, or a folder with `folder`), whatever the name: a device
    /// that lists names no file system would.
    pub fn list_also(&self, name: &str, folder: bool) {
        self.extra_entries
            .lock()
            .unwrap()
            .push((name.to_owned(), folder, 5));
    }

    /// Every listing also holds a file called `name` of `size` bytes,
    /// whatever its real size: a device that lies about sizes.
    pub fn list_also_sized(&self, name: &str, size: u64) {
        self.extra_entries
            .lock()
            .unwrap()
            .push((name.to_owned(), false, size));
    }

    /// From now on every listing goes on with `total` generated names
    /// (`name-<n>`), `batch` to an answer: a device listing a huge folder.
    pub fn list_many(&self, total: u64, batch: usize) {
        *self.generated.lock().unwrap() = Some((batch, Some(total), 0));
    }

    /// As [`Self::list_many`], each name padded to `name_len` bytes.
    pub fn list_many_long(&self, total: u64, batch: usize, name_len: usize) {
        *self.generated.lock().unwrap() = Some((batch, Some(total), name_len));
    }

    /// The next listing answer the server sends goes out as an ATTRS
    /// packet instead of a NAME one.
    pub fn answer_next_listing_wrongly(&self) {
        self.mangle_next_listing.store(true, Ordering::SeqCst);
    }

    /// From now on every listing never ends: answer after answer of
    /// `batch` generated names (0: empty answers), never the end.
    pub fn list_without_end(&self, batch: usize) {
        *self.generated.lock().unwrap() = Some((batch, None, 0));
    }

    /// Listings end with the folder's entries again.
    pub fn list_normally(&self) {
        *self.generated.lock().unwrap() = None;
    }

    /// From now on, each read and write is answered after `len / rate`
    /// seconds: the link trickles, but the device keeps answering.
    pub fn throttle(&self, bytes_per_second: u64) {
        *self.throttle.lock().unwrap() = Some(bytes_per_second);
    }

    /// Waits as long as the throttle says `len` bytes take.
    async fn slowed(&self, len: usize) {
        let rate = *self.throttle.lock().unwrap();
        if let Some(rate) = rate {
            tokio::time::sleep(std::time::Duration::from_secs_f64(len as f64 / rate as f64)).await;
        }
    }

    /// Waits while a hold covers `offset`.
    async fn held(&self, offset: u64) {
        let mut hold = self.hold.subscribe();
        let _ = hold
            .wait_for(|from| from.is_none_or(|from| offset < from))
            .await;
    }
}

/// One client's SFTP session over the served folder.
pub struct FolderServer {
    root: PathBuf,
    handles: HashMap<String, Open>,
    next: u64,
    quirks: Arc<SftpQuirks>,
}

enum Open {
    File(fs::File),
    /// A folder's entries, given out once, then generated ones if any.
    Folder(Option<Vec<File>>, Option<Generated>),
}

/// Names a listing makes up as it goes: `batch` an answer, from `next`
/// until `end` (never, for `None`).
struct Generated {
    name_len: usize,
    batch: usize,
    next: u64,
    end: Option<u64>,
}

impl FolderServer {
    pub fn new(root: PathBuf, quirks: Arc<SftpQuirks>) -> Self {
        Self {
            root,
            handles: HashMap::new(),
            next: 0,
            quirks,
        }
    }

    /// The path on disk of the SFTP path `path` (relative to the home), or
    /// a refusal for a locked one.
    fn local(&self, path: &str) -> Result<PathBuf, StatusReply> {
        let virtual_path = normalized(path);
        if virtual_path
            .components()
            .any(|component| component.as_os_str() == SFTP_LOCKED)
            && virtual_path
                .file_name()
                .is_some_and(|name| name != SFTP_LOCKED)
        {
            return Err(StatusCode::PermissionDenied.into());
        }
        Ok(self
            .root
            .join(virtual_path.strip_prefix("/").unwrap_or(&virtual_path)))
    }

    fn handle(&mut self, open: Open) -> String {
        self.next += 1;
        let handle = self.next.to_string();
        self.handles.insert(handle.clone(), open);
        handle
    }
}

/// `path` as an absolute path from the served folder, with `.` and `..`
/// applied (never above `/`).
fn normalized(path: &str) -> PathBuf {
    let mut parts: Vec<String> = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    PathBuf::from(format!("/{}", parts.join("/")))
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en-US".into(),
    }
}

/// The words of an answer [`Mangling`] never lets out
/// ([`SftpQuirks::never_answer`]).
const UNANSWERED: &str = "enodix-test: this answer is never sent";

/// The words at which [`Mangling`] ends SFTP ([`SftpQuirks::quit_after`]).
const QUITS: &str = "enodix-test: SFTP ends here";

fn quits() -> StatusReply {
    StatusReply::new(StatusCode::Failure).with_message(QUITS)
}

fn unanswered() -> StatusReply {
    StatusReply::new(StatusCode::Failure).with_message(UNANSWERED)
}

/// What an I/O error is in SFTP v3's few codes.
fn refusal(error: &io::Error) -> StatusReply {
    match error.kind() {
        io::ErrorKind::NotFound => StatusCode::NoSuchFile.into(),
        io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied.into(),
        _ => StatusCode::Failure.into(),
    }
}

fn attributes(metadata: &fs::Metadata) -> FileAttributes {
    let file_type = metadata.file_type();
    let kind = if file_type.is_symlink() {
        0o120000
    } else if file_type.is_dir() {
        0o040000
    } else if file_type.is_file() {
        0o100000
    } else {
        // Nothing but a pipe is made by the tests.
        0o010000
    };
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o7777
    };
    #[cfg(not(unix))]
    let permissions = match (file_type.is_dir(), metadata.permissions().readonly()) {
        (true, _) => 0o755,
        (false, true) => 0o444,
        (false, false) => 0o644,
    };
    let seconds = |time: io::Result<std::time::SystemTime>| {
        time.ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|since| since.as_secs() as u32)
    };
    FileAttributes {
        size: Some(metadata.len()),
        uid: Some(1000),
        user: None,
        gid: Some(1000),
        group: None,
        permissions: Some(kind | permissions),
        atime: seconds(metadata.accessed()),
        mtime: seconds(metadata.modified()),
    }
}

impl russh_sftp::server::Handler for FolderServer {
    type Error = StatusReply;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported.into()
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        let mut version = Version::new();
        if self.quirks.space.lock().unwrap().is_some() {
            version
                .extensions
                .insert("statvfs@openssh.com".into(), "2".into());
        }
        Ok(version)
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        _data: Vec<u8>,
    ) -> Result<russh_sftp::protocol::Packet, Self::Error> {
        let space = *self.quirks.space.lock().unwrap();
        match (request.as_str(), space) {
            ("statvfs@openssh.com", Some((free, total))) => {
                // block size, fragment size (1: exact bytes), blocks, free,
                // available, inodes, free, available, fs id, flags, name max.
                let fields = [1, 1, total, free, free, 0, 0, 0, 0, 0, 255u64];
                let data = fields.iter().flat_map(|n| n.to_be_bytes()).collect();
                Ok(russh_sftp::protocol::Packet::ExtendedReply(
                    russh_sftp::protocol::ExtendedReply { id, data },
                ))
            }
            _ => Err(StatusCode::OpUnsupported.into()),
        }
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        // Through links, as OpenSSH answers, to a file that is gone too;
        // what is not there as it is asked.
        let keeps_links = self.quirks.realpath_keeps_links.load(Ordering::SeqCst);
        let inside = self.local(&path).ok().and_then(|local| {
            if keeps_links {
                return None;
            }
            let root = fs::canonicalize(&self.root).ok()?;
            let real = fs::canonicalize(&local).ok().or_else(|| {
                let mut gone = local.parent()?.join(fs::read_link(&local).ok()?);
                while let Ok(further) = fs::read_link(&gone) {
                    gone = gone.parent()?.join(further);
                }
                let folder = fs::canonicalize(gone.parent()?).ok()?;
                Some(folder.join(gone.file_name()?))
            })?;
            real.strip_prefix(root).map(Path::to_owned).ok()
        });
        let path = match inside {
            Some(inside) => inside
                .components()
                .map(|part| format!("/{}", part.as_os_str().to_string_lossy()))
                .collect::<String>(),
            _ => normalized(&path).to_string_lossy().into_owned(),
        };
        let path = if path.is_empty() { "/".into() } else { path };
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        if self.quirks.unanswered(&path) {
            return Err(unanswered());
        }
        self.quirks.note_late(id, &path);
        let file = self.local(&path)?;
        let metadata = fs::metadata(&file).map_err(|e| refusal(&e))?;
        self.quirks.looked_at(&file);
        let mut attrs = attributes(&metadata);
        let less = *self.quirks.understate.lock().unwrap();
        attrs.size = attrs.size.map(|size| size.saturating_sub(less));
        if self.quirks.stat_without_type.load(Ordering::SeqCst) {
            attrs.permissions = attrs.permissions.map(|mode| mode & 0o7777);
        }
        Ok(Attrs { id, attrs })
    }

    async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        if self.quirks.unanswered(&path) {
            return Err(unanswered());
        }
        self.quirks.note_late(id, &path);
        let metadata = fs::symlink_metadata(self.local(&path)?).map_err(|e| refusal(&e))?;
        Ok(Attrs {
            id,
            attrs: attributes(&metadata),
        })
    }

    async fn fstat(&mut self, id: u32, handle: String) -> Result<Attrs, Self::Error> {
        match self.handles.get(&handle) {
            Some(Open::File(file)) => {
                let metadata = file.metadata().map_err(|e| refusal(&e))?;
                Ok(Attrs {
                    id,
                    attrs: attributes(&metadata),
                })
            }
            _ => Err(StatusCode::Failure.into()),
        }
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
        if let Some(delay) = self.quirks.listing_delay(&path) {
            tokio::time::sleep(delay).await;
        }
        let folder = self.local(&path)?;
        let mut files = Vec::new();
        for name in [".", ".."] {
            let metadata = fs::metadata(&folder).map_err(|e| refusal(&e))?;
            files.push(File::new(name, attributes(&metadata)));
        }
        for entry in fs::read_dir(&folder).map_err(|e| refusal(&e))? {
            let entry = entry.map_err(|e| refusal(&e))?;
            let metadata = fs::symlink_metadata(entry.path()).map_err(|e| refusal(&e))?;
            files.push(File::new(
                entry.file_name().to_string_lossy(),
                attributes(&metadata),
            ));
        }
        {
            for (name, is_folder, size) in self.quirks.extra_entries.lock().unwrap().iter() {
                let attrs = FileAttributes {
                    size: Some(*size),
                    permissions: Some(if *is_folder { 0o040755 } else { 0o100644 }),
                    ..FileAttributes::default()
                };
                files.push(File::new(name.as_str(), attrs));
            }
        }
        let generated = self
            .quirks
            .generated
            .lock()
            .unwrap()
            .map(|(batch, end, name_len)| Generated {
                name_len,
                batch,
                next: 0,
                end,
            });
        let handle = self.handle(Open::Folder(Some(files), generated));
        Ok(Handle { id, handle })
    }

    async fn readdir(&mut self, id: u32, handle: String) -> Result<Name, Self::Error> {
        match self.handles.get_mut(&handle) {
            Some(Open::Folder(entries, generated)) => match (entries.take(), generated) {
                (Some(mut files), _) => {
                    if self.quirks.listing_without_times.load(Ordering::SeqCst) {
                        for file in &mut files {
                            file.attrs.mtime = None;
                            file.attrs.atime = None;
                        }
                    }
                    Ok(Name { id, files })
                }
                (None, Some(made)) if made.end.is_none_or(|end| made.next < end) => {
                    let last = made.next.saturating_add(made.batch as u64);
                    let last = made.end.map_or(last, |end| last.min(end));
                    let attrs = FileAttributes {
                        size: Some(1),
                        permissions: Some(0o100644),
                        ..FileAttributes::default()
                    };
                    let files = (made.next..last)
                        .map(|n| {
                            let mut name = format!("name-{n}");
                            if made.name_len > 0 {
                                name.push('-');
                            }
                            while name.len() < made.name_len {
                                name.push('x');
                            }
                            File::new(name, attrs.clone())
                        })
                        .collect();
                    made.next = last;
                    Ok(Name { id, files })
                }
                (None, _) => Err(StatusCode::Eof.into()),
            },
            _ => Err(StatusCode::Failure.into()),
        }
    }

    async fn close(&mut self, id: u32, handle: String) -> Result<Status, Self::Error> {
        match self.handles.remove(&handle) {
            Some(_) => Ok(ok(id)),
            None => Err(StatusCode::Failure.into()),
        }
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: String,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        fs::create_dir(self.local(&path)?).map_err(|e| refusal(&e))?;
        if self.quirks.quits_after(&path) {
            return Err(quits());
        }
        let name = path.rsplit('/').next();
        if self.quirks.claim_lost_at.lock().unwrap().as_deref() == name {
            return Err(StatusCode::ConnectionLost.into());
        }
        Ok(ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: String) -> Result<Status, Self::Error> {
        fs::remove_dir(self.local(&path)?).map_err(|e| refusal(&e))?;
        Ok(ok(id))
    }

    async fn remove(&mut self, id: u32, filename: String) -> Result<Status, Self::Error> {
        let file = self.local(&filename)?;
        if self.quirks.refuse_remove.load(Ordering::SeqCst) {
            return Err(StatusCode::PermissionDenied.into());
        }
        if file.is_dir() {
            return Err(StatusCode::Failure.into());
        }
        fs::remove_file(file).map_err(|e| refusal(&e))?;
        Ok(ok(id))
    }

    /// SFTP v3's rename: an existing new name is a failure (Windows'
    /// rename would replace it).
    async fn rename(
        &mut self,
        id: u32,
        oldpath: String,
        newpath: String,
    ) -> Result<Status, Self::Error> {
        let from = self.local(&oldpath)?;
        let to = self.local(&newpath)?;
        if fs::symlink_metadata(&from).is_err() {
            return Err(StatusCode::NoSuchFile.into());
        }
        let asked = self.quirks.renames.fetch_add(1, Ordering::SeqCst) + 1;
        let from_here = self.quirks.fail_renames_from.load(Ordering::SeqCst);
        if (from_here != 0 && asked >= from_here)
            || asked == self.quirks.fail_rename_at.load(Ordering::SeqCst)
        {
            return Err(StatusCode::Failure.into());
        }
        if fs::symlink_metadata(&to).is_ok() && !self.quirks.rename_replaces.load(Ordering::SeqCst)
        {
            return Err(StatusCode::Failure.into());
        }
        fs::rename(from, to).map_err(|e| refusal(&e))?;
        if self.quirks.is_quiet_about(&newpath) {
            return Err(unanswered());
        }
        Ok(ok(id))
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: String,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        let file = self.local(&path)?;
        #[cfg(unix)]
        if let Some(mode) = attrs.permissions {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(mode & 0o7777))
                .map_err(|e| refusal(&e))?;
        }
        if let Some(seconds) = attrs.mtime {
            let time = UNIX_EPOCH + std::time::Duration::from_secs(u64::from(seconds));
            fs::OpenOptions::new()
                .write(true)
                .open(&file)
                .and_then(|open| open.set_modified(time))
                .map_err(|e| refusal(&e))?;
        }
        Ok(ok(id))
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        let path = self.local(&filename)?;
        if path.is_dir() {
            return Err(StatusCode::Failure.into());
        }
        let closed = self.quirks.closed_folder.lock().unwrap().clone();
        let folder = path.parent().and_then(Path::file_name);
        if closed.is_some_and(|name| folder == Some(name.as_ref())) && !path.exists() {
            return Err(StatusCode::PermissionDenied.into());
        }
        let writes = pflags.contains(OpenFlags::WRITE);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut options: fs::OpenOptions = pflags.into();
        #[cfg(unix)]
        if let Some(mode) = attrs.permissions {
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode & 0o777);
        }
        #[cfg(not(unix))]
        let _ = attrs;
        let file = options.open(path).map_err(|e| refusal(&e))?;
        if writes && self.quirks.is_quiet_about(&filename) {
            return Err(unanswered());
        }
        if writes && self.quirks.quits_after(&filename) {
            return Err(quits());
        }
        let handle = self.handle(Open::File(file));
        Ok(Handle { id, handle })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: String,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        self.quirks.held(offset).await;
        let Some(Open::File(file)) = self.handles.get_mut(&handle) else {
            return Err(StatusCode::Failure.into());
        };
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| refusal(&e))?;
        let mut data = vec![0; len as usize];
        let mut read = 0;
        while read < data.len() {
            match file.read(&mut data[read..]).map_err(|e| refusal(&e))? {
                0 => break,
                n => read += n,
            }
        }
        if read == 0 {
            return Err(StatusCode::Eof.into());
        }
        data.truncate(read);
        self.quirks.slowed(read).await;
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: String,
        offset: u64,
        mut data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        self.quirks.held(offset).await;
        self.quirks.slowed(data.len()).await;
        let full = *self.quirks.full_after.lock().unwrap();
        if full.is_some_and(|full| offset + data.len() as u64 > full) {
            return Err(StatusCode::Failure.into());
        }
        let keep = *self.quirks.keep_at_most.lock().unwrap();
        if let Some(keep) = keep {
            data.truncate(keep.saturating_sub(offset) as usize);
            if data.is_empty() {
                return Ok(ok(id));
            }
        }
        let Some(Open::File(file)) = self.handles.get_mut(&handle) else {
            return Err(StatusCode::Failure.into());
        };
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| refusal(&e))?;
        file.write_all(&data).map_err(|e| refusal(&e))?;
        Ok(ok(id))
    }
}

/// The server's side of the SFTP channel, which can send one listing
/// answer as the wrong kind of packet
/// ([`SftpQuirks::answer_next_listing_wrongly`]). russh-sftp's server writes
/// each packet with one `write_all`, so a write starts at a packet.
pub struct Mangling<S> {
    inner: S,
    quirks: Arc<SftpQuirks>,
    /// Bytes left of the packet being written.
    left: usize,
    /// Bytes left of a packet that is never sent
    /// ([`SftpQuirks::never_answer`]).
    dropping: usize,
    /// An answer held back, and when it goes out
    /// ([`SftpQuirks::answer_late`]).
    held: Option<(tokio::time::Instant, Vec<u8>)>,
    /// Bytes of a held answer, being written ahead of the next packet.
    sending: Vec<u8>,
    /// SFTP has ended: nothing more is read ([`SftpQuirks::quit_after`]).
    quit: bool,
}

impl<S> Mangling<S> {
    pub fn new(inner: S, quirks: Arc<SftpQuirks>) -> Self {
        Self {
            inner,
            quirks,
            left: 0,
            dropping: 0,
            held: None,
            sending: Vec::new(),
            quit: false,
        }
    }
}

/// `SSH_FXP_NAME` and `SSH_FXP_ATTRS`.
const NAME: u8 = 104;
const STATUS: u8 = 101;
const ATTRS: u8 = 105;

impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Mangling<S> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        if self.quit {
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Mangling<S> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        // An answer that is never sent goes nowhere, whole.
        if self.dropping == 0 && self.left == 0 && buf.len() >= 5 && buf[4] == STATUS {
            let marker = UNANSWERED.as_bytes();
            if buf.windows(marker.len()).any(|window| window == marker) {
                let length = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                self.dropping = 4 + length;
            }
            let marker = QUITS.as_bytes();
            if buf.windows(marker.len()).any(|window| window == marker) {
                self.quit = true;
                return std::task::Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
            }
        }
        if self.dropping > 0 {
            let taken = self.dropping.min(buf.len());
            self.dropping -= taken;
            return std::task::Poll::Ready(Ok(taken));
        }
        // An answer that goes out late is kept, whole, and written ahead of
        // the first packet that starts once it is due.
        if self.left == 0 && buf.len() >= 9 {
            let length = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            let id = u32::from_be_bytes([buf[5], buf[6], buf[7], buf[8]]);
            if buf.len() >= 4 + length {
                if let Some(after) = self.quirks.take_late(id) {
                    let due = tokio::time::Instant::now() + after;
                    self.held = Some((due, buf[..4 + length].to_vec()));
                    return std::task::Poll::Ready(Ok(4 + length));
                }
            }
            if self
                .held
                .as_ref()
                .is_some_and(|(due, _)| *due <= tokio::time::Instant::now())
            {
                let (_, packet) = self.held.take().unwrap();
                self.sending = packet;
            }
        }
        while self.left == 0 && !self.sending.is_empty() {
            let this = &mut *self;
            match std::pin::Pin::new(&mut this.inner).poll_write(cx, &this.sending) {
                std::task::Poll::Ready(Ok(written)) => {
                    this.sending.drain(..written);
                }
                other => return other,
            }
        }
        let starts = self.left == 0 && buf.len() >= 5;
        let mangle =
            starts && buf[4] == NAME && self.quirks.mangle_next_listing.load(Ordering::SeqCst);
        let changed = mangle.then(|| {
            let mut changed = buf.to_vec();
            changed[4] = ATTRS;
            changed
        });
        let out = changed.as_deref().unwrap_or(buf);
        let polled = std::pin::Pin::new(&mut self.inner).poll_write(cx, out);
        if let std::task::Poll::Ready(Ok(written)) = polled {
            if starts {
                let length = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                self.left = 4 + length;
                if mangle && written > 4 {
                    self.quirks
                        .mangle_next_listing
                        .store(false, Ordering::SeqCst);
                }
            }
            self.left = self.left.saturating_sub(written);
        }
        polled
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
