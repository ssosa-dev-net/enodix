//! The system's scheduler, behind a seam (#329): [`SystemScheduler`]
//! registers, removes and looks for the task of a schedule. The real ones
//! are [`TaskScheduler`] (Windows, through `schtasks.exe` and the task's
//! XML) and [`SystemdUser`] (Linux, unit files in the user's systemd folder
//! and `systemctl --user`); [`FolderScheduler`] writes the definitions to a
//! folder instead, for the smoke test; the tests have their own.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use super::stored::is_schedule_id;
use super::task::{
    fingerprint_in, task_folder, unit_name, unit_prefix, SystemTask, TaskDefinition,
};

/// Where the system keeps what runs by itself, as the app uses it.
pub trait SystemScheduler: Send + Sync {
    /// Registers `task`, in place of the current user's one of the same id
    /// if any; refused over another user's. One refused leaves theirs as it
    /// was.
    fn register(&self, task: &SystemTask) -> Result<(), String>;
    /// Removes the current user's task of the schedule `id`; done when
    /// they have none (another user's of that name is left alone).
    fn unregister(&self, id: &str) -> Result<(), String>;
    /// The fingerprint of the current user's task for the schedule `id`
    /// (`Some("")` when it has none the app can read), or `None` when
    /// they have no such task.
    fn fingerprint(&self, id: &str) -> Result<Option<String>, String>;
    /// The schedule ids of every task of the current user in the app's own
    /// place (Task Scheduler's folder named after it, the units named
    /// `<prefix>-schedule-<id>`), whichever copy or data folder registered
    /// them: what uninstalling removes. Never a task outside that place,
    /// one named otherwise, nor one of another user (Task Scheduler's
    /// folders are the whole computer's).
    fn listed(&self) -> Result<Vec<String>, String>;
    /// After the last task went (uninstalling): the app's own place goes
    /// too when the scheduler keeps one and it is empty. Best effort.
    fn tidy(&self) {}
}

/// Refused unless `id` is a schedule's id (the task's name and the units'
/// files are made from it).
fn checked(id: &str) -> Result<(), String> {
    if is_schedule_id(id) {
        Ok(())
    } else {
        Err(format!("{id:?} is not a schedule id"))
    }
}

/// What a program printed, for a message: its error output, else its
/// output, else its exit status.
fn said(program: &str, output: &Output) -> String {
    let text = |bytes: &[u8]| decode(bytes).trim().to_string();
    let error = text(&output.stderr);
    let out = text(&output.stdout);
    let what = if !error.is_empty() {
        error
    } else if !out.is_empty() {
        out
    } else {
        format!("it ended with {}", output.status)
    };
    format!("{program}: {what}")
}

/// Text a system program printed: UTF-16 when it starts with its byte
/// order mark, else UTF-8 (lossy).
fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn run(command: &mut Command) -> Result<Output, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(crate::process::NO_WINDOW);
    }
    let program = command.get_program().to_string_lossy().into_owned();
    command
        .output()
        .map_err(|error| format!("could not start {program}: {error}"))
}

/// A user as Task Scheduler names the one a task runs as: their SID
/// (`S-1-5-21-…`) and their account (`DOMAIN\user`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskUser {
    pub sid: String,
    pub account: Option<String>,
}

impl TaskUser {
    /// The user this process runs as (Windows; none elsewhere, or when the
    /// system does not say).
    pub fn current() -> Option<Self> {
        #[cfg(windows)]
        {
            let sid = crate::credentials::current_user_sid().ok()?;
            Some(Self {
                sid,
                account: crate::logging::system_user(),
            })
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// Whether the task whose XML (as `schtasks /Query /XML` prints it) is
    /// `xml` runs as this user: its principal names them, by SID or by
    /// `DOMAIN\user` (case ignored). A task whose principal names nobody,
    /// a group, or someone else is not theirs, and nor is one whose XML
    /// has no principal the app can read.
    pub fn owns(&self, xml: &str) -> bool {
        let sections = elements(xml, "Principals");
        let [principals] = sections.as_slice() else {
            return false;
        };
        let each = elements(principals, "Principal");
        !each.is_empty()
            && each.iter().all(|principal| {
                let users = elements(principal, "UserId");
                elements(principal, "GroupId").is_empty()
                    && matches!(users.as_slice(), [user] if self.is(&xml_unescaped(user.trim())))
            })
    }

    fn is(&self, user: &str) -> bool {
        let user = user.to_lowercase();
        user == self.sid.to_lowercase()
            || self
                .account
                .as_ref()
                .is_some_and(|account| user == account.to_lowercase())
    }
}

/// What each element `<name>…</name>` of `xml` holds (empty for
/// `<name/>`), in order; an element left open ends the list.
fn elements<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        // `<Principal` is not `<Principals>`.
        if !after.starts_with(['>', '/', ' ', '\t', '\r', '\n']) {
            rest = after;
            continue;
        }
        let Some(end_of_tag) = after.find('>') else {
            break;
        };
        if after[..end_of_tag].ends_with('/') {
            found.push("");
            rest = &after[end_of_tag + 1..];
            continue;
        }
        let inside = &after[end_of_tag + 1..];
        let Some(end) = inside.find(&close) else {
            break;
        };
        found.push(&inside[..end]);
        rest = &inside[end + close.len()..];
    }
    found
}

/// `text` with XML's five entities read back (what [`xml_text`] wrote).
fn xml_unescaped(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// A task of the app's name, and whose it is.
enum Found {
    None,
    /// The current user's: its XML.
    Mine(String),
    /// Another user's, or one whose user cannot be told.
    Theirs,
}

/// Windows' Task Scheduler, through `schtasks.exe`: each task in the
/// folder named after the app (`\<product>\<schedule id>`), registered
/// from its XML for the user who is logged on (interactive token: it runs
/// only while they are logged on, and no password is stored). The folder
/// is the whole computer's: every user's tasks of the app are in it, so
/// only those whose principal is the current user ([`TaskUser::owns`]) are
/// listed, replaced or removed; the others, and any whose user cannot be
/// read, are left alone.
#[derive(Debug, Clone)]
pub struct TaskScheduler {
    folder: String,
    /// Where the XML is written for `schtasks` to read, then removed.
    scratch: PathBuf,
    /// Who the tasks are the app's for (none known: no task is).
    user: Option<TaskUser>,
    program: PathBuf,
}

impl TaskScheduler {
    /// Tasks in the folder named after `product`; `scratch` is a folder of
    /// the app's where each task's XML is written for a moment.
    pub fn new(product: &str, scratch: impl Into<PathBuf>) -> Self {
        Self {
            folder: task_folder(product),
            scratch: scratch.into(),
            user: TaskUser::current(),
            program: Self::schtasks(),
        }
    }

    /// The same, asking `program` in place of `schtasks.exe`, for the tasks
    /// of `user` (for tests).
    #[must_use]
    pub fn with_program(mut self, program: impl Into<PathBuf>, user: TaskUser) -> Self {
        self.program = program.into();
        self.user = Some(user);
        self
    }

    /// The task's full name for the schedule `id`.
    pub fn task_name(&self, id: &str) -> String {
        format!("\\{}\\{id}", self.folder)
    }

    fn schtasks() -> PathBuf {
        std::env::var_os("SystemRoot").map_or_else(
            || PathBuf::from("schtasks.exe"),
            |root| PathBuf::from(root).join("System32").join("schtasks.exe"),
        )
    }

    /// The schedule ids in `listing`, what `schtasks /Query /TN
    /// \<folder>\ /FO CSV /NH` prints: each line's first field, kept
    /// only when it is `\<folder>\<schedule id>` exactly (so never a
    /// task of another folder, of a folder inside it, or named otherwise).
    pub fn ids_in_listing(&self, listing: &str) -> Vec<String> {
        let prefix = format!("\\{}\\", self.folder);
        let mut ids: Vec<String> = listing
            .lines()
            .filter_map(|line| line.trim_start_matches('\u{feff}').strip_prefix('"'))
            .filter_map(|line| line.split('"').next())
            .filter_map(|name| {
                let rest = name
                    .get(..prefix.len())
                    .filter(|start| start.eq_ignore_ascii_case(&prefix))?;
                let id = &name[rest.len()..];
                is_schedule_id(id).then(|| id.to_string())
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// The ids of the tasks in the app's folder the current user can see:
    /// none when there is no such folder, an error when Task Scheduler does
    /// not answer. schtasks says either in the user's language and ends the
    /// same way, so it is asked for all its tasks (Windows has its own).
    fn ids_there(&self) -> Result<Vec<String>, String> {
        let query = |of: &[&str]| {
            run(Command::new(&self.program)
                .arg("/Query")
                .args(of)
                .args(["/FO", "CSV", "/NH"]))
        };
        let folder = query(&["/TN", &format!("\\{}\\", self.folder)])?;
        let mut listing = decode(&folder.stdout);
        if !folder.status.success() {
            // One unreadable task makes a query fail too, with the others
            // listed: what either lists is there.
            let all = decode(&query(&[])?.stdout);
            if !all.lines().any(|line| line.starts_with("\"\\")) {
                return Err(said("Task Scheduler", &folder));
            }
            listing.push('\n');
            listing.push_str(&all);
        }
        Ok(self.ids_in_listing(&listing))
    }

    /// The task of the schedule `id`, and whose it is: none when there is
    /// none the current user can see, an error when it is there but cannot
    /// be shown, or when Task Scheduler does not answer.
    fn found(&self, id: &str) -> Result<Found, String> {
        checked(id)?;
        let output = run(Command::new(&self.program)
            .arg("/Query")
            .arg("/TN")
            .arg(self.task_name(id))
            .arg("/XML"))?;
        if !output.status.success() {
            return if self.ids_there()?.iter().any(|there| there == id) {
                Err(said("Task Scheduler", &output))
            } else {
                Ok(Found::None)
            };
        }
        let xml = decode(&output.stdout);
        Ok(match &self.user {
            Some(user) if user.owns(&xml) => Found::Mine(xml),
            _ => Found::Theirs,
        })
    }

    fn theirs(&self, id: &str) -> String {
        format!(
            "{} is another user's task, or one whose user cannot be read: left as it is",
            self.task_name(id)
        )
    }
}

impl SystemScheduler for TaskScheduler {
    fn register(&self, task: &SystemTask) -> Result<(), String> {
        let TaskDefinition::TaskXml(xml) = &task.definition else {
            return Err("Task Scheduler takes a task's XML".into());
        };
        checked(&task.id)?;
        if let Found::Theirs = self.found(&task.id)? {
            return Err(self.theirs(&task.id));
        }
        crate::private::make_folders(&self.scratch)
            .map_err(|error| format!("{}: {error}", self.scratch.display()))?;
        let file = self.scratch.join(format!("task-{}.xml", task.id));
        // UTF-16 with its byte order mark, as the XML says.
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
        crate::private::write(&file, bytes)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        let output = run(Command::new(&self.program)
            .arg("/Create")
            .arg("/TN")
            .arg(self.task_name(&task.id))
            .arg("/XML")
            .arg(&file)
            .arg("/F"));
        let _ = fs::remove_file(&file);
        let output = output?;
        if output.status.success() {
            Ok(())
        } else {
            Err(said("Task Scheduler", &output))
        }
    }

    fn unregister(&self, id: &str) -> Result<(), String> {
        if !matches!(self.found(id)?, Found::Mine(_)) {
            return Ok(());
        }
        let output = run(Command::new(&self.program)
            .arg("/Delete")
            .arg("/TN")
            .arg(self.task_name(id))
            .arg("/F"))?;
        if output.status.success() || self.fingerprint(id)?.is_none() {
            Ok(())
        } else {
            Err(said("Task Scheduler", &output))
        }
    }

    fn fingerprint(&self, id: &str) -> Result<Option<String>, String> {
        // Another user's counts as none: registering it again is refused,
        // and says so.
        Ok(match self.found(id)? {
            Found::Mine(xml) => Some(fingerprint_in(&xml).unwrap_or_default()),
            Found::None | Found::Theirs => None,
        })
    }

    fn listed(&self) -> Result<Vec<String>, String> {
        // An elevated query lists every user's tasks: only the current
        // user's are the app's here.
        let mut mine = Vec::new();
        for id in self.ids_there()? {
            if let Found::Mine(_) = self.found(&id)? {
                mine.push(id);
            }
        }
        Ok(mine)
    }

    /// The folder goes when it holds no task and no folder: schtasks
    /// cannot remove one, Task Scheduler's own object can (through
    /// PowerShell; the folder's name holds only letters, digits, blanks,
    /// `-`, `_` and `.`). Another user's tasks keep it: an elevated caller
    /// counts them in `GetTasks`, and Task Scheduler itself refuses to
    /// delete a folder that still holds a task, so one the caller cannot
    /// read keeps it too.
    fn tidy(&self) {
        let script = format!(
            "$ErrorActionPreference = 'Stop'; \
             $service = New-Object -ComObject Schedule.Service; $service.Connect(); \
             $root = $service.GetFolder('\\'); $folder = $root.GetFolder('{folder}'); \
             if ($folder.GetTasks(1).Count -eq 0 -and $folder.GetFolders(0).Count -eq 0) \
             {{ $root.DeleteFolder('{folder}', 0) }}",
            folder = self.folder
        );
        let powershell = std::env::var_os("SystemRoot").map_or_else(
            || PathBuf::from("powershell.exe"),
            |root| {
                PathBuf::from(root)
                    .join("System32")
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe")
            },
        );
        let _ = run(Command::new(powershell).args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ]));
    }
}

/// A systemd user timer and service per schedule, in the user's unit
/// folder (`$XDG_CONFIG_HOME/systemd/user`, else `~/.config/systemd/user`),
/// named `<product>-schedule-<id>`.
#[derive(Debug, Clone)]
pub struct SystemdUser {
    product: String,
    units: PathBuf,
    program: PathBuf,
}

impl SystemdUser {
    pub fn new(product: &str, units: impl Into<PathBuf>) -> Self {
        Self {
            product: product.to_string(),
            units: units.into(),
            program: PathBuf::from("systemctl"),
        }
    }

    /// The same, asking `program` in place of `systemctl` (for tests).
    #[must_use]
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }

    /// The user's unit folder, if their home is known.
    pub fn user_units() -> Option<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(config.join("systemd").join("user"))
    }

    /// The schedule ids of the units in `units` named
    /// `<prefix>-schedule-<schedule id>.timer` or `.service` exactly.
    pub fn ids_in_folder(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.units) else {
            return Vec::new();
        };
        let start = format!("{}-schedule-", unit_prefix(&self.product));
        let mut ids: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .filter_map(|name| {
                let unit = name
                    .strip_suffix(".timer")
                    .or_else(|| name.strip_suffix(".service"))?;
                let id = unit.strip_prefix(&start)?;
                is_schedule_id(id).then(|| id.to_string())
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    fn files(&self, id: &str) -> (PathBuf, PathBuf) {
        let name = unit_name(&self.product, id);
        (
            self.units.join(format!("{name}.service")),
            self.units.join(format!("{name}.timer")),
        )
    }

    fn systemctl(&self, arguments: &[&str]) -> Result<(), String> {
        let output = run(Command::new(&self.program).arg("--user").args(arguments))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(said("systemctl --user", &output))
        }
    }
}

impl SystemScheduler for SystemdUser {
    fn register(&self, task: &SystemTask) -> Result<(), String> {
        let TaskDefinition::Systemd { service, timer } = &task.definition else {
            return Err("systemd takes a service and a timer".into());
        };
        checked(&task.id)?;
        crate::private::make_folders(&self.units)
            .map_err(|error| format!("{}: {error}", self.units.display()))?;
        let (service_file, timer_file) = self.files(&task.id);
        // Both, or it is as good as new.
        let before = fs::read(&service_file).ok().zip(fs::read(&timer_file).ok());
        let timer_name = timer_file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let put = |service: &[u8], timer: &[u8]| {
            for (file, text) in [(&service_file, service), (&timer_file, timer)] {
                fs::write(file, text).map_err(|error| format!("{}: {error}", file.display()))?;
            }
            self.systemctl(&["daemon-reload"])?;
            self.systemctl(&["enable", "--now", &timer_name])
        };
        let done = put(service.as_bytes(), timer.as_bytes());
        if done.is_err() {
            // As it was: a unit left here would run at the next login.
            let _ = match &before {
                Some((service, timer)) => put(service, timer),
                None => self.unregister(&task.id),
            };
        }
        done
    }

    fn unregister(&self, id: &str) -> Result<(), String> {
        checked(id)?;
        let (service_file, timer_file) = self.files(id);
        if !service_file.exists() && !timer_file.exists() {
            return Ok(());
        }
        let timer_name = timer_file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        // A timer systemd no longer knows is not an error: its files go.
        let _ = self.systemctl(&["disable", "--now", &timer_name]);
        for file in [&timer_file, &service_file] {
            match fs::remove_file(file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("{}: {error}", file.display()))
                }
                _ => {}
            }
        }
        self.systemctl(&["daemon-reload"])
    }

    fn fingerprint(&self, id: &str) -> Result<Option<String>, String> {
        checked(id)?;
        let (service_file, timer_file) = self.files(id);
        if !timer_file.is_file() {
            return Ok(None);
        }
        let read = |file: &Path| {
            fs::read_to_string(file)
                .ok()
                .and_then(|text| fingerprint_in(&text))
        };
        Ok(Some(match (read(&service_file), read(&timer_file)) {
            (Some(one), Some(other)) if one == other => one,
            _ => String::new(),
        }))
    }

    fn listed(&self) -> Result<Vec<String>, String> {
        Ok(self.ids_in_folder())
    }
}

/// Writes each task's definition to a folder (`<id>.xml`, or
/// `<id>.service` and `<id>.timer`): what the smoke test uses, so that it
/// never registers a real task.
#[derive(Debug, Clone)]
pub struct FolderScheduler {
    folder: PathBuf,
}

impl FolderScheduler {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    fn files(&self, id: &str) -> Result<[PathBuf; 3], String> {
        checked(id)?;
        Ok(["xml", "service", "timer"].map(|kind| self.folder.join(format!("{id}.{kind}"))))
    }
}

impl SystemScheduler for FolderScheduler {
    fn register(&self, task: &SystemTask) -> Result<(), String> {
        crate::private::make_folders(&self.folder)
            .map_err(|error| format!("{}: {error}", self.folder.display()))?;
        self.unregister(&task.id)?;
        let [xml, service_file, timer_file] = self.files(&task.id)?;
        let written: Vec<(PathBuf, &String)> = match &task.definition {
            TaskDefinition::TaskXml(text) => vec![(xml, text)],
            TaskDefinition::Systemd { service, timer } => {
                vec![(service_file, service), (timer_file, timer)]
            }
        };
        for (file, text) in written {
            fs::write(&file, text).map_err(|error| format!("{}: {error}", file.display()))?;
        }
        Ok(())
    }

    fn unregister(&self, id: &str) -> Result<(), String> {
        for file in self.files(id)? {
            match fs::remove_file(&file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("{}: {error}", file.display()))
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn fingerprint(&self, id: &str) -> Result<Option<String>, String> {
        let [xml, service, _] = self.files(id)?;
        for file in [xml, service] {
            if let Ok(text) = fs::read_to_string(&file) {
                return Ok(Some(fingerprint_in(&text).unwrap_or_default()));
            }
        }
        Ok(None)
    }

    fn listed(&self) -> Result<Vec<String>, String> {
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return Ok(Vec::new());
        };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .filter_map(|name| {
                let (id, kind) = name.split_once('.')?;
                (matches!(kind, "xml" | "service" | "timer") && is_schedule_id(id))
                    .then(|| id.to_string())
            })
            .collect();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }
}
