//! The programs the core starts (a script job's interpreter, the Python
//! setup's venv and pip, the interpreter check), held together with every
//! process they start in turn, so that they end together: when cancelled
//! ([`Tree::stop`]), when the program has ended and its [`Tree`] is
//! dropped (what it left behind goes too), and when this process ends in
//! any way at all, a crash or a kill included, with no exit hook to run.
//!
//! - On Windows the program starts suspended, is put in a job object of
//!   its own that ends its processes when its last handle closes
//!   (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), and only then runs, so that
//!   nothing it starts is outside the job (a process cannot leave it: the
//!   job allows no breakaway), and whoever must know its processes knows
//!   them before it runs ([`start_telling`]). [`Tree::stop`] ends the job's
//!   processes; the only handle is the [`Tree`]'s, which the system closes
//!   when this process ends however it ends.
//! - Elsewhere the program leads a session and process group of its own
//!   ([`crate::python::quiet_command`]), and a keeper forked into that
//!   group before the program runs waits on a pipe whose only writing end
//!   is the [`Tree`]'s: once that closes (dropped, or this process ended
//!   however it ended), the keeper ends its process group, itself
//!   included. Being in the group, it also keeps the group's id from
//!   naming another group meanwhile. [`Tree::stop`] ends the group.
//!
//! Not covered (the notes say so too): on Windows, a program that has
//! something else start a process for it (a service, the task scheduler,
//! an application that was already running); elsewhere, a process that
//! leaves the group (`setsid`, `setpgid`, a daemon), and the keeper being
//! killed on its own.

use std::io;
use std::process::{Child, Command};

/// `CREATE_NO_WINDOW`: no console window flashes up.
#[cfg(windows)]
pub(crate) const NO_WINDOW: u32 = 0x0800_0000;

/// Makes the program `command` starts lead a session, and so a process group,
/// of its own (nothing on Windows).
#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) fn own_session(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid` is async-signal-safe and touches no memory of
        // the parent.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
}

/// A started program and the processes it starts: see the module.
pub(crate) struct Tree {
    pub(crate) child: Child,
    /// The job object holding them all (`None`: it could not be made,
    /// and [`Tree::stop`] falls back to ending the process tree).
    #[cfg(windows)]
    /// Shared only weakly (the credential agent's view of the job, #95):
    /// this is the one strong handle, so the job still ends with it.
    job: Option<std::sync::Arc<std::os::windows::io::OwnedHandle>>,
    /// The writing end of the keeper's pipe (`None`: no keeper, as the
    /// program leads no process group).
    #[cfg(unix)]
    _keeper: Option<io::PipeWriter>,
}

impl Tree {
    /// Ends the program and the processes it started, and waits for the
    /// program. Call it before the program has been waited for: until
    /// then its id cannot name anything else.
    pub(crate) fn stop(&mut self) {
        #[cfg(windows)]
        windows::stop(self.job.as_deref(), &self.child);
        // On Linux, the processes it started that left its group
        // (`setsid`, `setpgid`) end too, found by their parents while the
        // program still runs; one whose parent has ended already is not
        // found (#95, `docs/trust.md`). The group is stopped first, so that
        // nothing in it goes on when a child of its own is ended (a shell
        // script would run its next line).
        #[cfg(target_os = "linux")]
        if let Ok(group) = libc::pid_t::try_from(self.child.id()) {
            // SAFETY: a plain system call; the group is the program's.
            unsafe {
                libc::kill(-group, libc::SIGSTOP);
            }
            linux::end_descendants(self.child.id());
        }
        #[cfg(unix)]
        if let Ok(group) = libc::pid_t::try_from(self.child.id()) {
            // SAFETY: a plain system call; a negative id names the group
            // the program leads (it and its keeper keep that id theirs).
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Kills `child`, started without a [`Tree`], and waits for it; on Windows
/// with the programs it started that still run. Call it before the child has
/// been waited for: until then its id cannot name anything else.
pub(crate) fn end_with_its_programs(child: &mut Child) {
    #[cfg(windows)]
    windows::stop(None, child);
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(target_os = "linux")]
mod linux {
    //! The descendants of a process, from `/proc`, whatever group or
    //! session they are in.

    use std::collections::{HashMap, HashSet};

    /// Every process's parent, as `/proc` says now.
    fn parents() -> HashMap<i32, i32> {
        let mut parents = HashMap::new();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return parents;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<i32>().ok())
            else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                continue;
            };
            // `pid (name) state ppid ...`: the name may hold anything, so
            // read after its last `)`.
            let Some(rest) = stat.rfind(')').map(|at| &stat[at + 1..]) else {
                continue;
            };
            if let Some(parent) = rest.split_whitespace().nth(1).and_then(|p| p.parse().ok()) {
                parents.insert(pid, parent);
            }
        }
        parents
    }

    /// The descendants of `root` now, `root` not included.
    fn descendants(root: i32) -> HashSet<i32> {
        let parents = parents();
        let mut found = HashSet::new();
        let mut grew = true;
        while grew {
            grew = false;
            for (&pid, &parent) in &parents {
                if (parent == root || found.contains(&parent)) && found.insert(pid) {
                    grew = true;
                }
            }
        }
        found
    }

    /// Stops `root`'s descendants (so that they start no more), looks
    /// again until no new one shows, then ends them all.
    pub(super) fn end_descendants(root: u32) {
        let Ok(root) = i32::try_from(root) else {
            return;
        };
        let mut stopped = HashSet::new();
        for _ in 0..10 {
            let now = descendants(root);
            let new: Vec<i32> = now.difference(&stopped).copied().collect();
            if new.is_empty() {
                break;
            }
            for pid in new {
                // SAFETY: a plain system call on a process id.
                unsafe {
                    libc::kill(pid, libc::SIGSTOP);
                }
                stopped.insert(pid);
            }
        }
        for pid in stopped {
            // SAFETY: as above.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

impl Tree {
    /// The program and the processes it starts, as the credential agent
    /// recognises them (#95); `None` when they are not held together.
    fn members(&self) -> Option<crate::credentials::Members> {
        #[cfg(windows)]
        {
            self.job
                .as_ref()
                .map(|job| crate::credentials::Members::Job(std::sync::Arc::downgrade(job)))
        }
        #[cfg(unix)]
        {
            self._keeper.as_ref()?;
            libc::pid_t::try_from(self.child.id())
                .ok()
                .map(crate::credentials::Members::Group)
        }
    }
}

/// Starts `command` (made by [`crate::python::quiet_command`]) as a
/// [`Tree`]. On Unix, a program written a moment ago can be refused as
/// "text file busy" while another thread of this process is starting a
/// program of its own (its child briefly holds the file open for writing,
/// until it runs its own program): that passes in a moment, so it is tried
/// again for a while.
pub(crate) fn start(command: &mut Command) -> io::Result<Tree> {
    start_telling(command, |_| {})
}

/// Whether a program runs for a moment before [`start_telling`] can name its
/// processes: not on Windows, which starts it suspended.
pub(crate) const RUNS_BEFORE_IT_IS_KNOWN: bool = cfg!(not(windows));

/// [`start`], calling `tell` with the program's processes as the credential
/// agent recognises them (`None`: they are not held together) as soon as
/// they can be named: on Windows before the program runs at all; elsewhere
/// it runs already, as its start is known only once it does (#486). Not
/// called for a program that could not be started; one that could not be
/// let run (Windows) is ended after it.
pub(crate) fn start_telling(
    command: &mut Command,
    tell: impl FnOnce(Option<crate::credentials::Members>),
) -> io::Result<Tree> {
    #[cfg(windows)]
    {
        windows::start(command, tell)
    }
    #[cfg(unix)]
    {
        let tree = unix::start(command)?;
        tell(tree.members());
        Ok(tree)
    }
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::mem;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::ptr;

    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        OpenThread, ResumeThread, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
    };

    use super::{Tree, NO_WINDOW};

    pub(super) fn start(
        command: &mut Command,
        tell: impl FnOnce(Option<crate::credentials::Members>),
    ) -> io::Result<Tree> {
        // Suspended until it is in the job, so that nothing it starts
        // escapes the job, and until `tell` knows it.
        command.creation_flags(NO_WINDOW | CREATE_SUSPENDED);
        let child = command.spawn()?;
        let job = new_job().and_then(|job| {
            // SAFETY: both handles are open (the child's until it is
            // waited for, which has not happened).
            let assigned =
                unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) };
            if assigned == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(job)
            }
        });
        if let Err(error) = &job {
            eprintln!(
                "a started program is not held with the processes it starts ({error}): it may outlive the app"
            );
        }
        let mut tree = Tree {
            child,
            job: job.ok().map(std::sync::Arc::new),
        };
        tell(tree.members());
        if let Err(error) = resume(&tree.child) {
            let _ = tree.child.kill();
            let _ = tree.child.wait();
            return Err(error);
        }
        Ok(tree)
    }

    /// A job object that ends its processes when its last handle closes.
    fn new_job() -> io::Result<OwnedHandle> {
        // SAFETY: no name and no security attributes; the handle is owned
        // at once.
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a fresh handle that nothing else owns.
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: plain data, all zero is its empty value.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the structure and its size match the class asked for.
        let set = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if set == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    /// Lets the suspended `child` run: resumes its one thread.
    fn resume(child: &Child) -> io::Result<()> {
        let pid = child.id();
        // SAFETY: a snapshot of every thread, owned at once.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a fresh handle that nothing else owns.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: plain data; its size is set as the call requires.
        let mut entry: THREADENTRY32 = unsafe { mem::zeroed() };
        entry.dwSize = mem::size_of::<THREADENTRY32>() as u32;
        let mut resumed = false;
        // SAFETY: the snapshot is open and `entry` is sized.
        let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: a thread of the child; its handle is closed here.
                unsafe {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if !thread.is_null() {
                        resumed |= ResumeThread(thread) != u32::MAX;
                        CloseHandle(thread);
                    }
                }
            }
            // SAFETY: as for the first.
            more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        if resumed {
            Ok(())
        } else {
            Err(io::Error::other("the started program could not be let run"))
        }
    }

    pub(super) fn stop(job: Option<&OwnedHandle>, child: &Child) {
        match job {
            // SAFETY: the job's handle is open.
            Some(job) => unsafe {
                TerminateJobObject(job.as_raw_handle(), 1);
            },
            // Without a job: the process tree as it is now.
            None => {
                let _ = Command::new("taskkill")
                    .creation_flags(NO_WINDOW)
                    .args(["/T", "/F", "/PID", &child.id().to_string()])
                    .output();
            }
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::Tree;

    /// The highest descriptor the keeper closes when it cannot close them
    /// all at once.
    const MOST_DESCRIPTORS: libc::c_int = 65_536;

    pub(super) fn start(command: &mut Command) -> io::Result<Tree> {
        let (reader, writer) = io::pipe()?;
        let read_end = reader.as_raw_fd();
        let highest = highest_descriptor();
        // SAFETY: what runs between fork and exec only makes system calls
        // that are async-signal-safe and touches no memory of the parent.
        unsafe {
            command.pre_exec(move || {
                // Only a program that leads its own group gets a keeper:
                // ending the keeper's group must never end this process.
                if libc::getpgrp() != libc::getpid() {
                    return Ok(());
                }
                match libc::fork() {
                    -1 => Err(io::Error::last_os_error()),
                    0 => keep(read_end, highest),
                    _ => Ok(()),
                }
            });
        }
        let until = Instant::now() + Duration::from_secs(2);
        let child = loop {
            match command.spawn() {
                Err(error)
                    if error.kind() == io::ErrorKind::ExecutableFileBusy
                        && Instant::now() < until =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                result => break result?,
            }
        };
        // The keeper holds the reading end; this process only the writing
        // one (the program closed both when it started: they are
        // close-on-exec).
        drop(reader);
        Ok(Tree {
            child,
            _keeper: Some(writer),
        })
    }

    /// The keeper, in the program's process group: waits until the
    /// writing end of its pipe is closed everywhere, then ends the group.
    fn keep(read_end: libc::c_int, highest: libc::c_int) -> ! {
        // SAFETY: async-signal-safe calls only, in a child of fork.
        unsafe {
            // No handler of the parent's ever runs here.
            let mut all: libc::sigset_t = std::mem::zeroed();
            libc::sigfillset(&mut all);
            libc::sigprocmask(libc::SIG_SETMASK, &all, std::ptr::null_mut());
            // Keep only the pipe: the program's output pipes and the
            // parent's descriptors are not held open by the keeper.
            libc::dup2(read_end, 0);
            close_from(1, highest);
            let mut byte = 0u8;
            loop {
                let read = libc::read(0, std::ptr::from_mut(&mut byte).cast(), 1);
                if read > 0
                    || (read < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted)
                {
                    continue;
                }
                break;
            }
            libc::kill(0, libc::SIGKILL);
            libc::_exit(0)
        }
    }

    /// Closes every descriptor from `first` on.
    ///
    /// # Safety
    /// Only between fork and exec, or in a forked child.
    unsafe fn close_from(first: libc::c_int, highest: libc::c_int) {
        #[cfg(target_os = "linux")]
        // SAFETY: closes descriptors only.
        if unsafe { libc::syscall(libc::SYS_close_range, first as u32, u32::MAX, 0u32) } == 0 {
            return;
        }
        for descriptor in first..=highest {
            // SAFETY: closing a descriptor that may not be open is harmless.
            unsafe {
                libc::close(descriptor);
            }
        }
    }

    /// The highest descriptor this process may have open, as far as the
    /// keeper needs to close them one by one.
    fn highest_descriptor() -> libc::c_int {
        // SAFETY: plain data filled by the call.
        let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
            return MOST_DESCRIPTORS;
        }
        libc::c_int::try_from(limit.rlim_cur)
            .unwrap_or(MOST_DESCRIPTORS)
            .min(MOST_DESCRIPTORS)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::ffi::OsStr;
    use std::time::Duration;

    use super::*;

    /// The program does nothing until whoever must know its processes does
    /// (#486): a script cannot ask the agent before it is known.
    #[test]
    fn a_program_runs_only_once_its_processes_are_told() {
        let folder = tempfile::TempDir::new().unwrap();
        let ran = folder.path().join("ran.txt");
        let mut command = crate::python::quiet_command(OsStr::new("cmd.exe"), folder.path());
        command.args(["/C", "echo ran> ran.txt"]);
        let mut told = None;
        let mut tree = start_telling(&mut command, |members| {
            // Long enough for a program that runs to have written it.
            std::thread::sleep(Duration::from_millis(500));
            told = Some((members.is_some(), ran.exists()));
        })
        .unwrap();
        assert_eq!(told, Some((true, false)));
        assert!(tree.child.wait().unwrap().success());
        assert!(ran.exists());
    }
}
