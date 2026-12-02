//! The session logger: writes what sessions show to plain text files.
//!
//! Logs live under a per-user log folder ([`LogFolder`]), never in a
//! workspace, so they cannot end up in a shared repository. A workspace
//! host's logs go to `workspaces/<workspace>/<tree path>/<host>/`, a quick
//! connection's to `quick connect/<address or port>/`; each connection of a
//! session writes one file named after its local start time,
//! `YYYY-MM-DD_HH-MM-SS.log`. Whether a host is logged follows its resolved
//! `logging` setting (on by default).
//!
//! The text is what the terminal shows, line by line: terminal control
//! sequences are dropped, and backspaces, carriage returns and erasing
//! within a line are applied ([`PlainText`]). Logs can hold secrets the
//! device shows on screen.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use tokio::sync::oneshot;

use crate::workspace::{forbidden_in_file_names, is_device_name, HostId, Workspace};

/// The folder below the log folder for workspace hosts' logs.
pub(crate) const WORKSPACES: &str = "workspaces";

/// The folder below the log folder for quick connections' logs.
const QUICK_CONNECT: &str = "quick connect";

/// The longest line a log keeps; longer ones go on in the next line. Also
/// bounds how far device output can move the cursor (`ESC [ 999999999 C`).
const MAX_COLUMNS: usize = 4096;

/// The most parameter characters kept of a control sequence; the rest are
/// dropped (real sequences hold a few dozen at most).
const MAX_PARAMETERS: usize = 256;

/// The per-user folder all session logs go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFolder {
    root: PathBuf,
}

impl LogFolder {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder the logs of the workspace host `id` go to:
    /// `workspaces/<workspace folder name>/<tree path>/<host file name>`.
    /// `None` if the workspace has no such host.
    pub fn host_folder(&self, workspace: &Workspace, id: &HostId) -> Option<PathBuf> {
        workspace.host(id)?;
        Some(self.folder_of(workspace, id))
    }

    /// The folder the logs of the host `id` of `workspace` go to, whether
    /// or not the workspace has it (any more).
    pub(crate) fn folder_of(&self, workspace: &Workspace, id: &HostId) -> PathBuf {
        let mut folder = self.root.join(WORKSPACES).join(workspace_name(workspace));
        let (parents, file) = id.as_str().rsplit_once('/').unwrap_or(("", id.as_str()));
        for part in parents.split('/').filter(|part| !part.is_empty()) {
            folder.push(portable(part));
        }
        let host = Path::new(file)
            .file_stem()
            .map_or_else(|| file.into(), |stem| stem.to_string_lossy());
        folder.push(portable(&host));
        folder
    }

    /// Creates the host's log folder if it is not there yet (to show it
    /// before any session wrote to it) and returns it.
    pub fn create_host_folder(&self, workspace: &Workspace, id: &HostId) -> io::Result<PathBuf> {
        let folder = self.host_folder(workspace, id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{id} is not in the workspace"),
            )
        })?;
        fs::create_dir_all(&folder)?;
        Ok(folder)
    }

    /// Where sessions to the workspace host `id` are logged; `None` if its
    /// resolved `logging` setting is off (or there is no such host).
    pub fn host_log(&self, workspace: &Workspace, id: &HostId) -> Option<SessionLog> {
        let resolved = workspace.resolve_host(id)?;
        if !resolved.settings.logging.value {
            return None;
        }
        Some(
            SessionLog::new(self.host_folder(workspace, id)?)
                .with_timestamps(resolved.settings.log_timestamps.value),
        )
    }

    /// Where a session to something outside any workspace (a quick
    /// connection) is logged: `quick connect/<name>`, `name` being the
    /// address or serial port, made a portable folder name.
    pub fn quick_log(&self, name: &str) -> SessionLog {
        SessionLog::new(self.root.join(QUICK_CONNECT).join(portable(name)))
    }
}

/// Where one session is logged: a folder that gets a file per connection.
/// Nothing is written until the session connects.
///
/// Clones share the folder: when the host's logs move
/// ([`crate::history::carry`]), its open sessions log to the new folder
/// from then on, reconnections included.
#[derive(Debug, Clone)]
pub struct SessionLog {
    folder: Arc<Mutex<PathBuf>>,
    /// Write the time before each line.
    timestamps: bool,
    /// What each log file is written through, if not the file itself.
    sink: Option<Sink>,
    /// The most output waiting to be written, in bytes.
    queue_limit: usize,
}

/// How a log file is written: a function from the file to what the logger
/// writes to (see [`SessionLog::with_sink`]).
#[derive(Clone)]
struct Sink(Arc<dyn Fn(File) -> Box<dyn Write + Send> + Send + Sync>);

impl std::fmt::Debug for Sink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sink")
    }
}

/// How much of one session's output may wait to be written before its log
/// gives up (a disk or share that cannot keep up must not hold the session
/// back, #155).
const QUEUE_LIMIT: usize = 16 << 20;

/// How much output all session logs together may hold waiting to be
/// written: many sessions logging to one stalled share must not fill the
/// memory. A log that would go beyond it gives up as when its own queue
/// is full.
const TOTAL_LIMIT: usize = 256 << 20;

/// The output waiting to be written in all session logs, in bytes.
static TOTAL_QUEUED: AtomicUsize = AtomicUsize::new(0);

/// How long a closing session waits for its log to be written. A disk or
/// share whose writes never return must not keep the session from
/// closing: the log is then given up and left to its thread.
const FINISH_LIMIT: Duration = Duration::from_secs(3);

impl SessionLog {
    fn new(folder: PathBuf) -> Self {
        Self {
            folder: Arc::new(Mutex::new(folder)),
            timestamps: false,
            sink: None,
            queue_limit: QUEUE_LIMIT,
        }
    }

    /// The same log, writing through `sink` instead of straight to each
    /// file: it gets the open file and returns what is written to. For
    /// tests of a slow or failing disk; the writes are on the log's own
    /// thread.
    #[must_use]
    pub fn with_sink(
        mut self,
        sink: impl Fn(File) -> Box<dyn Write + Send> + Send + Sync + 'static,
    ) -> Self {
        self.sink = Some(Sink(Arc::new(sink)));
        self
    }

    /// The same log, giving up ("Not logging") once more than `bytes` of
    /// output wait to be written. The default is 16 MiB (and all logs
    /// together hold at most 256 MiB).
    #[must_use]
    pub fn with_queue_limit(mut self, bytes: usize) -> Self {
        self.queue_limit = bytes;
        self
    }

    /// The same log, writing the local time (`YYYY-MM-DD HH:MM:SS`, in
    /// brackets) before each line, for change records and timelines.
    #[must_use]
    pub fn with_timestamps(mut self, timestamps: bool) -> Self {
        self.timestamps = timestamps;
        self
    }

    pub fn folder(&self) -> PathBuf {
        self.folder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Logs to `folder` from now on, if it logs to `from` now; whether it
    /// did.
    pub(crate) fn move_folder(&self, from: &Path, folder: &Path) -> bool {
        let mut current = self.folder.lock().unwrap_or_else(PoisonError::into_inner);
        let moved = *current == from;
        if moved {
            *current = folder.to_path_buf();
        }
        moved
    }
}

impl PartialEq for SessionLog {
    fn eq(&self, other: &Self) -> bool {
        self.folder() == other.folder()
    }
}

impl Eq for SessionLog {}

/// A session log could not be written; the session goes on, unlogged from
/// then on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the session log {} could not be written ({reason}); the rest of this session is not logged", .path.display())]
pub struct LogFailure {
    /// The log file, or the folder that could not be created.
    pub path: PathBuf,
    pub reason: String,
}

impl LogFailure {
    fn new(path: &Path, error: &io::Error) -> Self {
        Self {
            path: path.to_path_buf(),
            reason: error.to_string(),
        }
    }
}

/// Tells the session's owner that logging stopped, once.
pub(crate) struct LogReporter {
    report: Box<dyn Fn(LogFailure) + Send + Sync>,
    reported: AtomicBool,
}

impl LogReporter {
    pub(crate) fn new(report: impl Fn(LogFailure) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            report: Box::new(report),
            reported: AtomicBool::new(false),
        })
    }

    fn report(&self, failure: LogFailure) {
        if !self.reported.swap(true, Ordering::AcqRel) {
            (self.report)(failure);
        }
    }
}

/// What the logger's thread is given: output, and the time it was read
/// (when lines are stamped).
struct Message {
    bytes: Vec<u8>,
    at: Option<chrono::DateTime<chrono::Local>>,
}

/// The output waiting for the logger's thread, shared with the session.
struct Queue {
    messages: VecDeque<Message>,
    /// Their bytes, counted in [`TOTAL_QUEUED`] too.
    bytes: usize,
    /// No more output comes: what is queued is written, then the file is
    /// closed.
    closed: bool,
    /// The log was given up: what was queued is dropped (its memory freed
    /// at once) and nothing more is written; the thread closes the file
    /// once the write it is in returns, if ever.
    abandoned: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn close(&self) {
        self.lock().closed = true;
        self.ready.notify_all();
    }

    fn abandon(&self) {
        let dropped = {
            let mut queue = self.lock();
            queue.abandoned = true;
            TOTAL_QUEUED.fetch_sub(queue.bytes, Ordering::AcqRel);
            queue.bytes = 0;
            std::mem::take(&mut queue.messages)
        };
        drop(dropped);
        self.ready.notify_all();
    }

    /// The next output to write, waiting for it; `None` once closed and
    /// written, or given up.
    fn next(&self) -> Option<Message> {
        let mut queue = self.lock();
        loop {
            if queue.abandoned {
                return None;
            }
            if let Some(message) = queue.messages.pop_front() {
                queue.bytes -= message.bytes.len();
                TOTAL_QUEUED.fetch_sub(message.bytes.len(), Ordering::AcqRel);
                return Some(message);
            }
            if queue.closed {
                return None;
            }
            queue = self
                .ready
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Writes one connection's output to its log file, on a thread of its own:
/// a slow disk or share never holds the reading of the device back (#155).
/// Output waits in a queue of at most [`SessionLog::with_queue_limit`]
/// bytes (and [`TOTAL_LIMIT`] for all logs); a queue that stays full ends
/// the logging, reported like any other failure, and what it held is
/// dropped. The file may be moved while it is open (with the host's
/// logs): writing goes on into it there.
pub(crate) struct Logger {
    shared: Arc<Shared>,
    /// The log gave up or failed: nothing more is queued.
    stopped: bool,
    limit: usize,
    timestamps: bool,
    reporter: Arc<LogReporter>,
    /// Resolves once the thread has closed the file.
    done: Option<oneshot::Receiver<()>>,
    /// The session's log, and the file's name in its folder.
    log: SessionLog,
    name: String,
}

/// The logger's thread: owns the file and the text.
struct Writer {
    file: File,
    sink: Box<dyn Write + Send>,
    log: SessionLog,
    name: String,
    text: PlainText,
    reporter: Arc<LogReporter>,
}

impl Logger {
    /// Creates the log file for a connection starting now, and the thread
    /// that writes it. Failures after this are given to `reporter`.
    pub(crate) fn start(log: &SessionLog, reporter: Arc<LogReporter>) -> Result<Self, LogFailure> {
        let folder = log.folder();
        fs::create_dir_all(&folder).map_err(|error| LogFailure::new(&folder, &error))?;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
        let mut attempt = 1;
        let (file, name) = loop {
            let name = match attempt {
                1 => format!("{stamp}.log"),
                n => format!("{stamp}_{n}.log"),
            };
            let path = folder.join(&name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => break (file, name),
                // Another connection started in the same second.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempt < 1000 => {
                    attempt += 1;
                }
                Err(error) => return Err(LogFailure::new(&path, &error)),
            }
        };
        let failure = |error: &io::Error| LogFailure::new(&folder.join(&name), error);
        let handle = file.try_clone().map_err(|error| failure(&error))?;
        let sink: Box<dyn Write + Send> = match &log.sink {
            None => Box::new(handle),
            Some(Sink(wrap)) => wrap(handle),
        };
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                messages: VecDeque::new(),
                bytes: 0,
                closed: false,
                abandoned: false,
            }),
            ready: Condvar::new(),
        });
        let (done, finished) = oneshot::channel();
        let writer = Writer {
            file,
            sink,
            log: log.clone(),
            name: name.clone(),
            text: PlainText::new(),
            reporter: reporter.clone(),
        };
        // Detached: closing waits for it only so long (`finish`).
        thread::Builder::new()
            .name("session log".into())
            .spawn({
                let shared = shared.clone();
                move || {
                    writer.run(&shared);
                    let _ = done.send(());
                }
            })
            .map_err(|error| failure(&error))?;
        Ok(Self {
            shared,
            stopped: false,
            limit: log.queue_limit,
            timestamps: log.timestamps,
            reporter,
            done: Some(finished),
            log: log.clone(),
            name,
        })
    }

    /// Where the file is now.
    fn path(&self) -> PathBuf {
        self.log.folder().join(&self.name)
    }

    /// Queues output to be logged; never waits for the disk. `false`: the
    /// log has stopped (the failure was reported), so there is no point in
    /// calling again.
    pub(crate) fn write(&mut self, bytes: &[u8]) -> bool {
        if self.stopped {
            return false;
        }
        let mut queue = self.shared.lock();
        if queue.abandoned {
            // The thread stopped after a write failed (it reported that).
            self.stopped = true;
            return false;
        }
        let waiting = queue.bytes;
        let full = waiting > 0
            && (waiting + bytes.len() > self.limit
                || TOTAL_QUEUED.load(Ordering::Acquire) + bytes.len() > TOTAL_LIMIT);
        if full {
            drop(queue);
            self.give_up("the disk or share is too slow to keep up");
            return false;
        }
        queue.bytes += bytes.len();
        TOTAL_QUEUED.fetch_add(bytes.len(), Ordering::AcqRel);
        queue.messages.push_back(Message {
            bytes: bytes.to_vec(),
            at: self.timestamps.then(chrono::Local::now),
        });
        drop(queue);
        self.shared.ready.notify_one();
        true
    }

    /// Stops logging: reports why, and drops what is queued.
    fn give_up(&mut self, reason: &str) {
        self.stopped = true;
        self.reporter.report(LogFailure {
            path: self.path(),
            reason: reason.into(),
        });
        self.shared.abandon();
    }

    /// Waits until everything queued is written, with the unfinished last
    /// line, and the file is closed; a failure is reported. Waits at most
    /// [`FINISH_LIMIT`], without holding up the runtime: a disk or share
    /// that takes longer is given up (reported, the rest dropped) and its
    /// thread left to end when its write returns.
    pub(crate) async fn finish(mut self) {
        self.shared.close();
        if let Some(done) = self.done.take() {
            if tokio::time::timeout(FINISH_LIMIT, done).await.is_err() {
                self.give_up("it was not finished writing when the session closed");
            }
        }
    }
}

impl Drop for Logger {
    /// Without `finish`: what is queued is still written, unwaited for.
    fn drop(&mut self) {
        self.shared.close();
    }
}

impl Writer {
    fn run(mut self, shared: &Shared) {
        while let Some(message) = shared.next() {
            let lines = self.text.push(&message.bytes);
            if let Err(failure) = self.write_text(&lines, message.at) {
                // The rest is dropped; the session finds out.
                self.reporter.report(failure);
                shared.abandon();
                return;
            }
        }
        let rest = self.text.finish();
        let at = self.log.timestamps.then(chrono::Local::now);
        let result = self.write_text(&rest, at).and_then(|()| {
            self.sink
                .flush()
                .and_then(|()| self.file.sync_all())
                .map_err(|error| LogFailure::new(&self.path(), &error))
        });
        if let Err(failure) = result {
            self.reporter.report(failure);
        }
    }

    fn path(&self) -> PathBuf {
        self.log.folder().join(&self.name)
    }

    fn write_text(
        &mut self,
        text: &str,
        at: Option<chrono::DateTime<chrono::Local>>,
    ) -> Result<(), LogFailure> {
        if text.is_empty() {
            return Ok(());
        }
        let stamped;
        let text = if let Some(at) = at {
            let stamp = at.format("[%Y-%m-%d %H:%M:%S] ");
            stamped = text
                .split_inclusive('\n')
                .map(|line| format!("{stamp}{line}"))
                .collect::<String>();
            &stamped
        } else {
            text
        };
        self.sink
            .write_all(text.as_bytes())
            .map_err(|error| LogFailure::new(&self.path(), &error))
    }
}

/// Turns terminal output into plain text lines, as the terminal would show
/// each line: control sequences (colours, cursor movement, titles, modes)
/// are dropped; backspace and carriage return move within the line, so
/// that what is typed over replaces what was there; erase-in-line and
/// cursor left/right/column are applied. Trailing blanks are dropped and
/// lines end with `\n`. Bytes that are not UTF-8 become U+FFFD.
#[derive(Debug, Default)]
pub struct PlainText {
    line: Vec<char>,
    cursor: usize,
    /// The start of a UTF-8 character whose other bytes have not come yet.
    pending: Vec<u8>,
    escape: Escape,
}

/// Where the text is within a control sequence.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
enum Escape {
    #[default]
    None,
    /// After ESC.
    Esc,
    /// After ESC and intermediate bytes (such as `ESC (` choosing a charset).
    Intermediate,
    /// A control sequence (`ESC [`), with its parameter bytes so far.
    Csi(String),
    /// A string (OSC `ESC ]`, ended by BEL or ST; DCS, SOS, PM, APC ended
    /// by ST), and whether an ESC just came.
    Text { osc: bool, esc: bool },
}

impl PlainText {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes more output and returns the lines it completed, each ending
    /// with `\n` (empty if none).
    pub fn push(&mut self, bytes: &[u8]) -> String {
        let mut out = String::new();
        let mut input = std::mem::take(&mut self.pending);
        input.extend_from_slice(bytes);
        let mut rest = &input[..];
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    self.text(text, &mut out);
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    // Checked valid by `from_utf8`.
                    self.text(std::str::from_utf8(valid).unwrap_or(""), &mut out);
                    match error.error_len() {
                        Some(len) => {
                            self.char(char::REPLACEMENT_CHARACTER, &mut out);
                            rest = &after[len..];
                        }
                        None => {
                            // A character cut short: wait for the rest.
                            self.pending = after.to_vec();
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    /// The unfinished last line, ended with `\n`, if it shows anything;
    /// the text then starts afresh.
    pub fn finish(&mut self) -> String {
        let mut out = String::new();
        if !self.pending.is_empty() {
            self.pending.clear();
            self.char(char::REPLACEMENT_CHARACTER, &mut out);
        }
        self.escape = Escape::None;
        let line = self.take_line();
        if !line.is_empty() {
            out.push_str(&line);
            out.push('\n');
        }
        out
    }

    /// Forgets the unfinished last line (what a pager showed, once it is
    /// answered): the cursor goes back to its start.
    pub fn clear_line(&mut self) {
        self.line.clear();
        self.cursor = 0;
    }

    /// The unfinished last line as it shows now, without trailing blanks
    /// (such as a prompt waiting for input). It stays unfinished.
    pub fn current_line(&self) -> String {
        let line: String = self.line.iter().collect();
        line.trim_end().to_string()
    }

    fn text(&mut self, text: &str, out: &mut String) {
        for c in text.chars() {
            self.char(c, out);
        }
    }

    fn char(&mut self, c: char, out: &mut String) {
        match std::mem::take(&mut self.escape) {
            Escape::None => self.plain(c, out),
            Escape::Esc => {
                self.escape = match c {
                    '[' => Escape::Csi(String::new()),
                    ']' => Escape::Text {
                        osc: true,
                        esc: false,
                    },
                    'P' | 'X' | '^' | '_' => Escape::Text {
                        osc: false,
                        esc: false,
                    },
                    '\u{20}'..='\u{2f}' => Escape::Intermediate,
                    // A single-character sequence (keypad mode, save cursor,
                    // reverse index, ...).
                    _ => Escape::None,
                }
            }
            Escape::Intermediate => {
                if matches!(c, '\u{20}'..='\u{2f}') {
                    self.escape = Escape::Intermediate;
                }
            }
            Escape::Csi(mut params) => match c {
                '\u{20}'..='\u{3f}' => {
                    // Device output decides how long a sequence is: one
                    // that never ends must not grow without bound (#118).
                    if params.len() < MAX_PARAMETERS {
                        params.push(c);
                    }
                    self.escape = Escape::Csi(params);
                }
                '\u{40}'..='\u{7e}' => self.control(c, &params),
                // ESC breaks the sequence off and starts another.
                '\u{1b}' => self.escape = Escape::Esc,
                // Another control character still acts, as in a terminal,
                // and the sequence goes on.
                c if c < '\u{20}' => {
                    self.plain(c, out);
                    self.escape = Escape::Csi(params);
                }
                // Anything else breaks the sequence off.
                _ => {}
            },
            Escape::Text { osc, esc } => {
                if esc {
                    // ST (`ESC \`) ends it; another ESC starts a sequence.
                    if c != '\\' {
                        self.escape = Escape::Esc;
                        self.char(c, out);
                    }
                } else if c == '\u{1b}' {
                    self.escape = Escape::Text { osc, esc: true };
                } else if !(osc && c == '\u{7}') && c != '\u{9c}' {
                    self.escape = Escape::Text { osc, esc: false };
                }
            }
        }
    }

    /// A character outside any sequence.
    fn plain(&mut self, c: char, out: &mut String) {
        match c {
            '\u{1b}' => self.escape = Escape::Esc,
            // The 8-bit forms of CSI, OSC and the other strings.
            '\u{9b}' => self.escape = Escape::Csi(String::new()),
            '\u{9d}' => {
                self.escape = Escape::Text {
                    osc: true,
                    esc: false,
                }
            }
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => {
                self.escape = Escape::Text {
                    osc: false,
                    esc: false,
                }
            }
            '\n' => self.end_line(out),
            '\r' => self.cursor = 0,
            '\u{8}' => self.cursor = self.cursor.saturating_sub(1),
            '\t' => self.put('\t', out),
            c if c.is_control() => {}
            c => self.put(c, out),
        }
    }

    /// Ends the current line.
    fn end_line(&mut self, out: &mut String) {
        out.push_str(&self.take_line());
        out.push('\n');
    }

    /// A control sequence's final character.
    fn control(&mut self, last: char, params: &str) {
        // Private sequences (`ESC [ ? ...`) only set modes.
        if params.starts_with(['?', '<', '=', '>']) {
            return;
        }
        let count = || {
            params
                .split(';')
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(1)
        };
        match last {
            // Device output decides the counts: the cursor stays within
            // the longest line kept.
            'C' => self.cursor = (self.cursor + count()).min(MAX_COLUMNS - 1),
            'D' => self.cursor = self.cursor.saturating_sub(count()),
            'G' => self.cursor = count().min(MAX_COLUMNS) - 1,
            // Erase characters: blanks over them.
            'X' => {
                let end = (self.cursor + count()).min(self.line.len());
                if self.cursor < end {
                    self.line[self.cursor..end].fill(' ');
                }
            }
            // Delete characters: the rest of the line moves left.
            'P' => {
                if self.cursor < self.line.len() {
                    let end = (self.cursor + count()).min(self.line.len());
                    self.line.drain(self.cursor..end);
                }
            }
            // Insert blanks: the rest of the line moves right.
            '@' => {
                if self.cursor < self.line.len() {
                    let blanks = count().min(MAX_COLUMNS - self.cursor);
                    let at = self.cursor;
                    self.line.splice(at..at, std::iter::repeat_n(' ', blanks));
                    self.line.truncate(MAX_COLUMNS);
                }
            }
            'K' => match params {
                "" | "0" => self.line.truncate(self.cursor),
                "1" => {
                    let end = (self.cursor + 1).min(self.line.len());
                    self.line[..end].fill(' ');
                }
                "2" => self.line.clear(),
                _ => {}
            },
            _ => {}
        }
    }

    /// Writes `c` at the cursor, over what is there. A line reaching
    /// [`MAX_COLUMNS`] goes on in the next.
    fn put(&mut self, c: char, out: &mut String) {
        if self.cursor >= MAX_COLUMNS {
            self.end_line(out);
        }
        if self.cursor > self.line.len() {
            self.line.resize(self.cursor, ' ');
        }
        if self.cursor == self.line.len() {
            self.line.push(c);
        } else {
            self.line[self.cursor] = c;
        }
        self.cursor += 1;
    }

    /// The current line without trailing blanks; the next starts empty.
    fn take_line(&mut self) -> String {
        let line: String = std::mem::take(&mut self.line).into_iter().collect();
        self.cursor = 0;
        line.trim_end().to_string()
    }
}

/// `name` as a file name every system accepts: characters file names
/// cannot hold become `_`, as does a trailing dot or space; a Windows
/// device name gets a leading `_`; an empty name is `_`.
fn portable(name: &str) -> String {
    let mut name: String = name
        .trim()
        .chars()
        .map(|c| if forbidden_in_file_names(c) { '_' } else { c })
        .collect();
    if name.ends_with('.') {
        name.pop();
        name.push('_');
    }
    if name.is_empty() {
        return "_".into();
    }
    if is_device_name(&name) {
        name.insert(0, '_');
    }
    name
}

/// The workspace's name in log paths: its folder's name.
fn workspace_name(workspace: &Workspace) -> String {
    let name = workspace
        .root()
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.is_empty() {
        "workspace".into()
    } else {
        portable(&name)
    }
}
