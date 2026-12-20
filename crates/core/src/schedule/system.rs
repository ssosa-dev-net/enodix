//! The system's scheduler, behind a seam (#329): [`SystemScheduler`]
//! registers, removes and looks for the task of a schedule. The real ones
//! are [`TaskScheduler`] (Windows, through `schtasks.exe` and the task's
//! XML) and [`SystemdUser`] (Linux, unit files in the user's systemd folder
//! and `systemctl --user`); [`FolderScheduler`] writes the definitions to a
//! folder instead, for the smoke test; the tests have their own.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use super::task::{fingerprint_in, task_folder, unit_name, SystemTask, TaskDefinition};

/// Where the system keeps what runs by itself, as the app uses it.
pub trait SystemScheduler: Send + Sync {
    /// Registers `task`, in place of the one of the same id if any.
    fn register(&self, task: &SystemTask) -> Result<(), String>;
    /// Removes the task of the schedule `id`; done when there is none.
    fn unregister(&self, id: &str) -> Result<(), String>;
    /// The fingerprint of the task registered for the schedule `id`
    /// (`Some("")` when it has none the app can read), or `None` when
    /// there is no such task.
    fn fingerprint(&self, id: &str) -> Result<Option<String>, String>;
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

/// Windows' Task Scheduler, through `schtasks.exe`: each task in the
/// folder named after the app (`\<product>\<schedule id>`), registered
/// from its XML for the user who is logged on (interactive token: it runs
/// only while they are logged on, and no password is stored).
#[derive(Debug, Clone)]
pub struct TaskScheduler {
    folder: String,
    /// Where the XML is written for `schtasks` to read, then removed.
    scratch: PathBuf,
}

impl TaskScheduler {
    /// Tasks in the folder named after `product`; `scratch` is a folder of
    /// the app's where each task's XML is written for a moment.
    pub fn new(product: &str, scratch: impl Into<PathBuf>) -> Self {
        Self {
            folder: task_folder(product),
            scratch: scratch.into(),
        }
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
}

impl SystemScheduler for TaskScheduler {
    fn register(&self, task: &SystemTask) -> Result<(), String> {
        let TaskDefinition::TaskXml(xml) = &task.definition else {
            return Err("Task Scheduler takes a task's XML".into());
        };
        crate::private::make_folders(&self.scratch)
            .map_err(|error| format!("{}: {error}", self.scratch.display()))?;
        let file = self.scratch.join(format!("task-{}.xml", task.id));
        // UTF-16 with its byte order mark, as the XML says.
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
        crate::private::write(&file, bytes)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        let output = run(Command::new(Self::schtasks())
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
        if self.fingerprint(id)?.is_none() {
            return Ok(());
        }
        let output = run(Command::new(Self::schtasks())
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
        let output = run(Command::new(Self::schtasks())
            .arg("/Query")
            .arg("/TN")
            .arg(self.task_name(id))
            .arg("/XML"))?;
        if !output.status.success() {
            // schtasks says "cannot find" in the user's language: any
            // failure to show it counts as none, and registering it again
            // says what is wrong if something is.
            return Ok(None);
        }
        Ok(Some(
            fingerprint_in(&decode(&output.stdout)).unwrap_or_default(),
        ))
    }
}

/// A systemd user timer and service per schedule, in the user's unit
/// folder (`$XDG_CONFIG_HOME/systemd/user`, else `~/.config/systemd/user`),
/// named `<product>-schedule-<id>`.
#[derive(Debug, Clone)]
pub struct SystemdUser {
    product: String,
    units: PathBuf,
}

impl SystemdUser {
    pub fn new(product: &str, units: impl Into<PathBuf>) -> Self {
        Self {
            product: product.to_string(),
            units: units.into(),
        }
    }

    /// The user's unit folder, if their home is known.
    pub fn user_units() -> Option<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(config.join("systemd").join("user"))
    }

    fn files(&self, id: &str) -> (PathBuf, PathBuf) {
        let name = unit_name(&self.product, id);
        (
            self.units.join(format!("{name}.service")),
            self.units.join(format!("{name}.timer")),
        )
    }

    fn systemctl(arguments: &[&str]) -> Result<(), String> {
        let output = run(Command::new("systemctl").arg("--user").args(arguments))?;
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
        crate::private::make_folders(&self.units)
            .map_err(|error| format!("{}: {error}", self.units.display()))?;
        let (service_file, timer_file) = self.files(&task.id);
        for (file, text) in [(&service_file, service), (&timer_file, timer)] {
            fs::write(file, text).map_err(|error| format!("{}: {error}", file.display()))?;
        }
        Self::systemctl(&["daemon-reload"])?;
        let timer_name = timer_file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self::systemctl(&["enable", "--now", &timer_name])
    }

    fn unregister(&self, id: &str) -> Result<(), String> {
        let (service_file, timer_file) = self.files(id);
        if !service_file.exists() && !timer_file.exists() {
            return Ok(());
        }
        let timer_name = timer_file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        // A timer systemd no longer knows is not an error: its files go.
        let _ = Self::systemctl(&["disable", "--now", &timer_name]);
        for file in [&timer_file, &service_file] {
            match fs::remove_file(file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("{}: {error}", file.display()))
                }
                _ => {}
            }
        }
        Self::systemctl(&["daemon-reload"])
    }

    fn fingerprint(&self, id: &str) -> Result<Option<String>, String> {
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

    fn files(&self, id: &str) -> [PathBuf; 3] {
        ["xml", "service", "timer"].map(|kind| self.folder.join(format!("{id}.{kind}")))
    }
}

impl SystemScheduler for FolderScheduler {
    fn register(&self, task: &SystemTask) -> Result<(), String> {
        crate::private::make_folders(&self.folder)
            .map_err(|error| format!("{}: {error}", self.folder.display()))?;
        self.unregister(&task.id)?;
        let [xml, service_file, timer_file] = self.files(&task.id);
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
        for file in self.files(id) {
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
        let [xml, service, _] = self.files(id);
        for file in [xml, service] {
            if let Ok(text) = fs::read_to_string(&file) {
                return Ok(Some(fingerprint_in(&text).unwrap_or_default()));
            }
        }
        Ok(None)
    }
}
