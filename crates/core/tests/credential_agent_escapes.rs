//! Programs outside every job that ask the credential agent (#95), and
//! what a yes covers (review rounds 4 and 5).
//!
//! - A script that has a process outside its job ask: on Linux through
//!   `setsid` (that process descends from the job, so it is refused with
//!   no question), on Windows through WMI (another ancestry: the user is
//!   asked, and nothing is given without a yes).
//! - A yes is proven by the approval it hands out, never by ancestry: a
//!   script that keeps it in memory and gives it to its next run of the
//!   headless binary on stdin (as the Python package does) is not asked
//!   again; another script is, and so is the binary a job starts outside
//!   its job. On Windows a process started under the approved script's
//!   name (its parent named by whoever starts it) is asked again.
//! - A no is not kept; a job's process that shows an approval gets only
//!   its job's logins.
//! - Cancelling a job (Linux) ends a process that left its process group.
//!
//! The processes are this test binary run again as helpers. The headless
//! binary is played by a copy of this test binary named `enodix-cli`.

mod support;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::credentials::{
    AgentAccess, AgentApproval, AgentEndpoint, AgentQuestion, AgentServer, AgentStore,
    CredentialProfile, CredentialStore, MemoryStore, ProfileAuth, Profiles, AGENT_TOKEN_VARIABLE,
    CLI_NAME,
};
use enodix_core::job::{
    self, HostState, Job, JobEvent, JobOptions, JobReport, JobStep, JobTarget, ScriptOptions,
};
use enodix_core::workspace::Workspace;
use support::processes::{self, PIDS_VARIABLE, ROLE_VARIABLE};
use support::python::FakePython;
use tempfile::TempDir;

const SCOPE: &str = "escapes-test";
const ASKER: &str = "escaped asker";
const ESCAPER: &str = "escaper";
/// Runs the headless binary's stand-in `RUNS_VARIABLE` times, one after
/// the other, then waits to be released: a script run by hand.
const CALLER: &str = "caller";
/// Started by WMI for a job (Windows): starts the asker naming the
/// approved script as its parent.
#[cfg(windows)]
const SPOOFER: &str = "spoofer";
#[cfg(target_os = "linux")]
const SLEEPER: &str = "escaped sleeper";
const DATA_VARIABLE: &str = "ENODIX_TEST_DATA";
/// How the escaper starts the asker: `setsid` (Unix), `wmi` (Windows),
/// `spoof` (Windows: WMI, then a parent named), `sleeper` (Linux: a
/// process that only waits), `inside` (it asks itself, as the job's
/// process).
const WAY_VARIABLE: &str = "ENODIX_TEST_ESCAPE";
/// The program the escaper or the caller starts as the asker (default:
/// this test binary).
const ASKER_PROGRAM_VARIABLE: &str = "ENODIX_TEST_ASKER_PROGRAM";
/// The file the asker writes its answer to (default `answers.txt`).
const ANSWERS_VARIABLE: &str = "ENODIX_TEST_ANSWERS";
/// Set: the asker reads the approval it shows from the first line of its
/// stdin, as the headless binary does with `--approval-from-stdin`.
const APPROVAL_STDIN_VARIABLE: &str = "ENODIX_TEST_APPROVAL_STDIN";
/// The file the asker writes the approval it was handed to, if any
/// (default `approval.txt`): its stand-in for the binary's JSON.
const RECEIVED_VARIABLE: &str = "ENODIX_TEST_RECEIVED";
/// The profiles the asker asks for, separated by `;` (default `lab`).
const NAMES_VARIABLE: &str = "ENODIX_TEST_NAMES";
/// The approval the job's own process shows (`inside`).
const JOB_APPROVAL_VARIABLE: &str = "ENODIX_TEST_JOB_APPROVAL";
const RUNS_VARIABLE: &str = "ENODIX_TEST_RUNS";
const WAIT: Duration = Duration::from_secs(60);
const HELPER_ARGS: [&str; 5] = ["--exact", "helper", "--nocapture", "--test-threads=1", "-q"];

#[test]
fn helper() {
    processes::play();
    match processes::role().as_deref() {
        Some(ASKER) => ask(),
        Some(ESCAPER) => escape(),
        Some(CALLER) => call(),
        #[cfg(windows)]
        Some(SPOOFER) => spoof(),
        #[cfg(target_os = "linux")]
        Some(SLEEPER) => sleep(),
        _ => {}
    }
}

fn out_dir() -> PathBuf {
    PathBuf::from(std::env::var_os(PIDS_VARIABLE).unwrap())
}

fn write_whole(path: &Path, text: &str) {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, text).unwrap();
    fs::rename(&temporary, path).unwrap();
}

fn asker_program() -> PathBuf {
    std::env::var_os(ASKER_PROGRAM_VARIABLE)
        .map_or_else(|| std::env::current_exe().unwrap(), PathBuf::from)
}

/// Asks for each of `names` without a token, showing `approval`: what it
/// got, a line each, and the approval it was handed, if any.
fn ask_for(names: &str, approval: Option<AgentApproval>) -> (String, Option<AgentApproval>) {
    let data = PathBuf::from(std::env::var_os(DATA_VARIABLE).unwrap());
    let store = AgentStore::connect_with(&AgentEndpoint::for_data_folder(&data), None)
        .unwrap()
        .expect("the agent listens")
        .with_approval(approval);
    let got: Vec<String> = names
        .split(';')
        .map(|name| match store.get(SCOPE, name) {
            Ok(Some(profile)) => format!("given {}", profile.username),
            Ok(None) => "none".into(),
            Err(error) => format!("refused {error}"),
        })
        .collect();
    (got.join("\n"), store.received_approval())
}

/// Asks for the `lab` profile (or `NAMES_VARIABLE`'s) without a token;
/// writes what it got, and the approval it was handed.
fn ask() -> ! {
    let approval = std::env::var_os(APPROVAL_STDIN_VARIABLE).and_then(|_| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        let text = line.trim();
        (!text.is_empty()).then(|| AgentApproval::from_text(text))
    });
    let names = std::env::var(NAMES_VARIABLE).unwrap_or_else(|_| "lab".into());
    let (got, received) = ask_for(&names, approval);
    let out = out_dir();
    if let Some(received) = received {
        let file = std::env::var(RECEIVED_VARIABLE).unwrap_or_else(|_| "approval.txt".into());
        write_whole(&out.join(file), received.as_str());
    }
    let file = std::env::var(ANSWERS_VARIABLE).unwrap_or_else(|_| "answers.txt".into());
    write_whole(&out.join(file), &got);
    std::process::exit(0)
}

/// A script run by hand: runs the asker `RUNS_VARIABLE` times, each after
/// the last, keeping the approval it is handed in memory and giving it to
/// the next run on stdin (as the Python package does); then says it is
/// ready and waits for `release` before it ends.
fn call() -> ! {
    let out = out_dir();
    let runs: usize = std::env::var(RUNS_VARIABLE).unwrap().parse().unwrap();
    let mut held: Option<String> = None;
    for run in 0..runs {
        let received = format!("approval-{run}.txt");
        let mut child = Command::new(asker_program())
            .args(HELPER_ARGS)
            .env(ROLE_VARIABLE, ASKER)
            .env(ANSWERS_VARIABLE, format!("answers-{run}.txt"))
            .env(APPROVAL_STDIN_VARIABLE, "1")
            .env(RECEIVED_VARIABLE, &received)
            .env_remove(AGENT_TOKEN_VARIABLE)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let line = format!("{}\n", held.as_deref().unwrap_or(""));
        child
            .stdin
            .take()
            .unwrap()
            .write_all(line.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
        if let Ok(text) = fs::read_to_string(out.join(&received)) {
            held = Some(text);
        }
    }
    write_whole(&out.join("ready.txt"), "");
    let until = Instant::now() + WAIT;
    while !out.join("release").exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::process::exit(0)
}

#[cfg(target_os = "linux")]
fn sleep() -> ! {
    write_whole(
        &out_dir().join("sleeper.pid"),
        &std::process::id().to_string(),
    );
    std::thread::sleep(WAIT);
    std::process::exit(0)
}

/// Started by WMI for the job's script (Windows): starts the asker with the
/// approved script (`caller.pid`) named as its parent, and says how that
/// went in `spoof.txt`.
#[cfg(windows)]
fn spoof() -> ! {
    let out = out_dir();
    let parent: u32 = fs::read_to_string(out.join("caller.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let started = spawn_with_parent(&asker_program(), parent, &[(ROLE_VARIABLE, ASKER)]);
    write_whole(&out.join("spoof.txt"), &format!("{started:?}"));
    std::process::exit(0)
}

/// Starts `program` (as a helper) with the process `parent` named as its
/// parent (`PROC_THREAD_ATTRIBUTE_PARENT_PROCESS`), as any program of the
/// user may; waits for it to end.
#[cfg(windows)]
fn spawn_with_parent(program: &Path, parent: u32, env: &[(&str, &str)]) -> Result<u32, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
        OpenProcess, UpdateProcThreadAttribute, WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT,
        EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_CREATE_PROCESS,
        PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, STARTUPINFOEXW,
    };
    // SAFETY: plain system calls on buffers and handles this function
    // owns; each handle is closed before it returns.
    unsafe {
        let parent_handle = OpenProcess(PROCESS_CREATE_PROCESS, 0, parent);
        if parent_handle.is_null() {
            return Err(format!("open parent: {}", std::io::Error::last_os_error()));
        }
        let mut size = 0usize;
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
        let mut buffer = vec![0u8; size];
        let list = buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0 {
            CloseHandle(parent_handle);
            return Err("init list".into());
        }
        let mut handle_value = parent_handle;
        if UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PARENT_PROCESS as usize,
            &mut handle_value as *mut _ as *mut _,
            std::mem::size_of_val(&handle_value),
            std::ptr::null_mut(),
            std::ptr::null(),
        ) == 0
        {
            DeleteProcThreadAttributeList(list);
            CloseHandle(parent_handle);
            return Err(format!("update: {}", std::io::Error::last_os_error()));
        }
        let mut block: Vec<u16> = Vec::new();
        let given = env.iter().map(|(n, v)| (n.to_string(), v.to_string()));
        for (name, value) in std::env::vars()
            .filter(|(name, _)| !env.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)))
            .chain(given)
        {
            block.extend(std::ffi::OsStr::new(&format!("{name}={value}")).encode_wide());
            block.push(0);
        }
        block.push(0);
        let mut line: Vec<u16> = std::ffi::OsStr::new(&format!(
            "\"{}\" {}",
            program.display(),
            HELPER_ARGS.join(" ")
        ))
        .encode_wide()
        .chain(Some(0))
        .collect();
        let mut info: STARTUPINFOEXW = std::mem::zeroed();
        info.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        info.lpAttributeList = list;
        let mut process: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            std::ptr::null(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            block.as_ptr() as *const _,
            std::ptr::null(),
            &info.StartupInfo,
            &mut process,
        );
        DeleteProcThreadAttributeList(list);
        CloseHandle(parent_handle);
        if ok == 0 {
            return Err(format!("create: {}", std::io::Error::last_os_error()));
        }
        let waited = WaitForSingleObject(process.hProcess, 30_000);
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
        if waited != WAIT_OBJECT_0 {
            return Err("the child did not end".into());
        }
        Ok(process.dwProcessId)
    }
}

/// The job's script: starts the asker outside the job, then waits for its
/// answer (or, for the sleeper, until it is cancelled); `inside`, asks
/// itself.
fn escape() -> ! {
    let out = out_dir();
    let way = std::env::var(WAY_VARIABLE).unwrap();
    if way == "inside" {
        let approval = std::env::var(JOB_APPROVAL_VARIABLE)
            .ok()
            .map(AgentApproval::from_text);
        let names = std::env::var(NAMES_VARIABLE).unwrap_or_else(|_| "lab".into());
        let (got, received) = ask_for(&names, approval);
        write_whole(
            &out.join("received.txt"),
            if received.is_some() { "yes" } else { "no" },
        );
        write_whole(&out.join("answers.txt"), &got);
        std::process::exit(0)
    }
    let exe = asker_program();
    #[cfg(target_os = "linux")]
    let role = if way == "sleeper" { SLEEPER } else { ASKER };
    #[cfg(windows)]
    let role = if way == "spoof" { SPOOFER } else { ASKER };
    #[cfg(all(not(target_os = "linux"), not(windows)))]
    let role = ASKER;
    let mut vars: Vec<(String, String)> = vec![
        (ROLE_VARIABLE.into(), role.into()),
        (PIDS_VARIABLE.into(), out.display().to_string()),
        (DATA_VARIABLE.into(), std::env::var(DATA_VARIABLE).unwrap()),
    ];
    if let Ok(asker) = std::env::var(ASKER_PROGRAM_VARIABLE) {
        vars.push((ASKER_PROGRAM_VARIABLE.into(), asker));
    }
    let started: Result<(), String> = match way.as_str() {
        #[cfg(unix)]
        "setsid" | "sleeper" => {
            use std::os::unix::process::CommandExt;
            let mut command = Command::new(&exe);
            command.args(HELPER_ARGS).env_remove(AGENT_TOKEN_VARIABLE);
            for (name, value) in &vars {
                command.env(name, value);
            }
            // SAFETY: setsid is async-signal-safe.
            unsafe {
                command.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
            command.spawn().map(|_| ()).map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        "wmi" | "spoof" => {
            // Started by the WMI service: none of our environment, so a
            // batch file sets it (not the job's own `asker.cmd`). The
            // spoofer is this test binary itself, which then starts the
            // asker.
            let program = if way == "spoof" {
                std::env::current_exe().unwrap()
            } else {
                exe.clone()
            };
            let batch = out.join("escaped.cmd");
            let mut text = String::from("@echo off\r\n");
            for (name, value) in &vars {
                text.push_str(&format!("set \"{name}={value}\"\r\n"));
            }
            text.push_str(&format!(
                "\"{}\" {}\r\n",
                program.display(),
                HELPER_ARGS.join(" ")
            ));
            fs::write(&batch, text).unwrap();
            let line = format!("cmd /c \"{}\"", batch.display());
            let script = format!(
                "$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine='{}'}}; exit $r.ReturnValue",
                line.replace('\'', "''")
            );
            Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .status()
                .map_err(|e| e.to_string())
                .and_then(|s| {
                    if s.success() {
                        Ok(())
                    } else {
                        Err(format!("wmi: {s}"))
                    }
                })
        }
        other => Err(format!("no way {other} here")),
    };
    write_whole(
        &out.join("escape.txt"),
        &started.map_or_else(|e| format!("failed {e}"), |()| "started".into()),
    );
    let until = Instant::now() + WAIT;
    while way != "sleeper" && !out.join("answers.txt").exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    if way == "sleeper" {
        std::thread::sleep(WAIT);
    }
    std::process::exit(0)
}

fn read_when_there(path: &Path) -> String {
    let until = Instant::now() + WAIT;
    loop {
        if let Ok(text) = fs::read_to_string(path) {
            return text;
        }
        assert!(Instant::now() < until, "{} never came", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How the test's "user" answers the `n`th question (from 0): `None`, not
/// at all.
type Answers = fn(usize) -> Option<bool>;

struct Lab {
    temp: TempDir,
    workspace: Workspace,
    store: Arc<MemoryStore>,
    access: Arc<AgentAccess>,
    questions: Arc<Mutex<Vec<AgentQuestion>>>,
    _agent: AgentServer,
}

impl Lab {
    /// The job's workspace open in the app; the user answers each question
    /// with `answer` (`None`: never).
    fn new(answer: Option<bool>) -> Self {
        match answer {
            None => Self::answering(|_| None),
            Some(true) => Self::answering(|_| Some(true)),
            Some(false) => Self::answering(|_| Some(false)),
        }
    }

    fn answering(answers: Answers) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("ws");
        for (path, text) in [
            ("_workspace.yaml", format!("id: {SCOPE}\n")),
            (
                "Site/r1.yaml",
                "address: 192.0.2.1\ncredential_profile: lab\n".into(),
            ),
            (
                "Other/r2.yaml",
                "address: 192.0.2.2\ncredential_profile: other\n".into(),
            ),
            ("scripts/escape.py", "print('escapes')\n".into()),
        ] {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let workspace = Workspace::open(&root).unwrap();
        let store = MemoryStore::new();
        store
            .put(
                SCOPE,
                &CredentialProfile {
                    name: "lab".into(),
                    username: "lab-user".into(),
                    auth: ProfileAuth::Password {
                        password: "pw".into(),
                    },
                    enable_secret: None,
                },
            )
            .unwrap();
        store
            .put(
                SCOPE,
                &CredentialProfile {
                    name: "other".into(),
                    username: "other-user".into(),
                    auth: ProfileAuth::Password {
                        password: "pw2".into(),
                    },
                    enable_secret: None,
                },
            )
            .unwrap();
        let store = Arc::new(store);
        let access = AgentAccess::open_to(SCOPE);
        access.set_question_timeout(Duration::from_millis(500));
        let questions = Arc::new(Mutex::new(Vec::new()));
        let keeping = questions.clone();
        let answering = Arc::downgrade(&access);
        access.on_question(move |question| {
            let index = {
                let mut kept = keeping.lock().unwrap();
                kept.push(question.clone());
                kept.len() - 1
            };
            if let (Some(allow), Some(access)) = (answers(index), answering.upgrade()) {
                access.answer_question(question.id, allow);
            }
            true
        });
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let agent = AgentServer::start(
            AgentEndpoint::for_data_folder(&data),
            store.clone(),
            access.clone(),
        )
        .unwrap();
        Self {
            temp,
            workspace,
            store,
            access,
            questions,
            _agent: agent,
        }
    }

    fn data(&self) -> PathBuf {
        self.temp.path().join("data")
    }

    fn asked(&self) -> usize {
        self.questions.lock().unwrap().len()
    }

    /// A copy of this test binary named as the headless binary.
    fn cli(&self) -> PathBuf {
        let folder = self.temp.path().join("bin");
        fs::create_dir_all(&folder).unwrap();
        let cli = folder.join(format!("{CLI_NAME}{}", std::env::consts::EXE_SUFFIX));
        if !cli.exists() {
            fs::copy(std::env::current_exe().unwrap(), &cli).unwrap();
        }
        cli
    }

    /// A script run by hand (outside every job): runs `asker` `runs` times
    /// and waits in `out` until released.
    fn by_hand(&self, out: &Path, asker: &Path, runs: usize) -> std::process::Child {
        fs::create_dir_all(out).unwrap();
        Command::new(std::env::current_exe().unwrap())
            .args(HELPER_ARGS)
            .env(ROLE_VARIABLE, CALLER)
            .env(PIDS_VARIABLE, out)
            .env(DATA_VARIABLE, self.data())
            .env(ASKER_PROGRAM_VARIABLE, asker)
            .env(RUNS_VARIABLE, runs.to_string())
            .env_remove(AGENT_TOKEN_VARIABLE)
            .spawn()
            .unwrap()
    }

    fn start(&self, way: &str, out: &Path, asker: Option<&Path>) -> Job {
        self.start_with(way, out, asker, &[])
    }

    /// As [`Self::start`], with more of the script's environment.
    fn start_with(
        &self,
        way: &str,
        out: &Path,
        asker: Option<&Path>,
        more: &[(&str, &str)],
    ) -> Job {
        fs::create_dir_all(out).unwrap();
        let python = FakePython::running(
            out,
            "asker",
            &processes::tree_line(),
            &processes::tree_line(),
        );
        let profiles = Profiles::new(self.store.as_ref(), &self.workspace);
        let plan = job::plan(
            &self.workspace,
            &profiles,
            &JobTarget::Folder {
                path: "Site".into(),
            },
            &JobStep::Script {
                path: "scripts/escape.py".into(),
            },
        )
        .unwrap();
        let mut environment: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
            (ROLE_VARIABLE.into(), ESCAPER.into()),
            (PIDS_VARIABLE.into(), out.into()),
            (DATA_VARIABLE.into(), self.data().into()),
            (WAY_VARIABLE.into(), way.into()),
        ];
        if let Some(asker) = asker {
            environment.push((ASKER_PROGRAM_VARIABLE.into(), asker.into()));
        }
        for (name, value) in more {
            environment.push(((*name).into(), (*value).into()));
        }
        let options = JobOptions {
            script: Some(ScriptOptions {
                interpreter: python.path.clone(),
                cli: None,
                environment,
                agent: Some(self.access.clone()),
            }),
            ..JobOptions::default()
        };
        job::start(&support::manager(), plan, options).unwrap()
    }
}

async fn finish(job: &mut Job) -> JobReport {
    loop {
        let event = tokio::time::timeout(WAIT, job.next())
            .await
            .expect("the job ends")
            .expect("the job reports its end");
        if let JobEvent::Finished(report) = event {
            return report;
        }
    }
}

fn wait_for_exit(mut child: std::process::Child) {
    let until = Instant::now() + WAIT;
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until, "the helper did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_process_a_job_started_outside_its_job_is_refused_with_no_question() {
    let lab = Lab::new(Some(true));
    let out = lab.temp.path().join("job");
    let mut job = lab.start("setsid", &out, None);
    let report = finish(&mut job).await;
    assert_eq!(
        report.hosts[0].state,
        HostState::Done,
        "{}",
        report.hosts[0].output
    );
    let got = read_when_there(&out.join("answers.txt"));
    assert!(got.starts_with("refused"), "{got}");
    // Never put to the user: the job could have it ask in its place.
    assert_eq!(lab.asked(), 0);
    let request = &lab.access.recent()[0];
    assert!(request.outside, "{request:?}");
    assert!(request
        .refused
        .as_deref()
        .is_some_and(|why| why.contains("a job started outside its job")));
}

#[cfg(windows)]
#[tokio::test]
async fn a_process_wmi_starts_for_a_job_gets_nothing_without_the_users_yes() {
    let lab = Lab::new(None);
    let out = lab.temp.path().join("job");
    let mut job = lab.start("wmi", &out, None);
    let report = finish(&mut job).await;
    assert_eq!(
        report.hosts[0].state,
        HostState::Done,
        "{}",
        report.hosts[0].output
    );
    assert_eq!(read_when_there(&out.join("escape.txt")), "started");
    let got = read_when_there(&out.join("answers.txt"));
    assert!(got.starts_with("refused"), "{got}");
    let questions = lab.questions.lock().unwrap().clone();
    assert_eq!(questions.len(), 1, "{questions:?}");
    assert_eq!(questions[0].name, "lab");
    let request = &lab.access.recent()[0];
    assert!(request.outside, "{request:?}");
    assert_eq!(request.job, None);
    assert!(!request.found);
}

#[cfg(windows)]
#[tokio::test]
async fn a_process_wmi_starts_for_a_job_gets_the_open_workspaces_login_only_after_a_yes() {
    let lab = Lab::new(Some(true));
    let out = lab.temp.path().join("job");
    let mut job = lab.start("wmi", &out, None);
    finish(&mut job).await;
    assert_eq!(read_when_there(&out.join("answers.txt")), "given lab-user");
    assert_eq!(lab.asked(), 1);
}

/// R5-1: the yes holds for whoever keeps the approval it handed out: the
/// script gives it to its next run of the binary (on stdin), which is not
/// asked again. Another script is: it has its own.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_yes_holds_for_the_script_that_keeps_its_approval_and_no_other() {
    let lab = Lab::new(Some(true));
    let cli = lab.cli();
    let first = lab.temp.path().join("first");
    let script = lab.by_hand(&first, &cli, 2);
    let script_pid = script.id();
    read_when_there(&first.join("ready.txt"));
    assert_eq!(
        fs::read_to_string(first.join("answers-0.txt")).unwrap(),
        "given lab-user"
    );
    assert_eq!(
        fs::read_to_string(first.join("answers-1.txt")).unwrap(),
        "given lab-user"
    );
    // One question: the second run showed the approval the first was
    // handed, and was handed none.
    let questions = lab.questions.lock().unwrap().clone();
    assert_eq!(questions.len(), 1, "{questions:?}");
    assert!(first.join("approval-0.txt").exists());
    assert!(!first.join("approval-1.txt").exists());
    // The script is named on the question, for the user's information.
    assert_eq!(questions[0].caller_process, Some(script_pid));
    let program = questions[0].program.to_lowercase();
    assert!(program.contains(CLI_NAME), "{program}");
    let decisions = lab.access.decisions();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].scope, SCOPE);
    assert_eq!(decisions[0].caller, questions[0].caller);

    // Another script, the same binary: asked again, and its own approval.
    let second = lab.temp.path().join("second");
    let other = lab.by_hand(&second, &cli, 1);
    read_when_there(&second.join("ready.txt"));
    assert_eq!(
        fs::read_to_string(second.join("answers-0.txt")).unwrap(),
        "given lab-user"
    );
    assert_eq!(lab.asked(), 2);
    assert_ne!(
        fs::read_to_string(first.join("approval-0.txt")).unwrap(),
        fs::read_to_string(second.join("approval-0.txt")).unwrap()
    );
    fs::write(first.join("release"), "").unwrap();
    fs::write(second.join("release"), "").unwrap();
    wait_for_exit(script);
    wait_for_exit(other);
}

/// R4-1, the reviewer's case: after a yes given by hand, the very same
/// binary started for a job's script by WMI (Windows) or `setsid` (Linux)
/// gets nothing, the file replaced or not.
#[cfg(any(windows, target_os = "linux"))]
#[tokio::test]
async fn a_yes_given_by_hand_does_not_cover_the_cli_a_job_starts_outside_its_job() {
    // Yes to the first question only.
    let lab = Lab::answering(|index| (index == 0).then_some(true));
    let cli = lab.cli();
    let by_hand = lab.temp.path().join("by-hand");
    let script = lab.by_hand(&by_hand, &cli, 1);
    assert_eq!(
        read_when_there(&by_hand.join("answers-0.txt")),
        "given lab-user"
    );
    // The file replaced meanwhile (as anyone of the user can).
    fs::copy(std::env::current_exe().unwrap(), &cli).unwrap();

    let out = lab.temp.path().join("job");
    let way = if cfg!(windows) { "wmi" } else { "setsid" };
    let mut job = lab.start(way, &out, Some(&cli));
    finish(&mut job).await;
    let got = read_when_there(&out.join("answers.txt"));
    assert!(got.starts_with("refused"), "{got}");
    // Windows: asked again (and no answer). Linux: not even asked.
    let expected = if cfg!(windows) { 2 } else { 1 };
    assert_eq!(lab.asked(), expected);

    fs::write(by_hand.join("release"), "").unwrap();
    wait_for_exit(script);
}

/// A no is not kept: the script's next run is asked again (and hands
/// out nothing to keep).
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_no_is_not_kept() {
    let lab = Lab::new(Some(false));
    let cli = lab.cli();
    let out = lab.temp.path().join("script");
    let script = lab.by_hand(&out, &cli, 2);
    read_when_there(&out.join("ready.txt"));
    for run in 0..2 {
        let got = fs::read_to_string(out.join(format!("answers-{run}.txt"))).unwrap();
        assert!(got.starts_with("refused"), "{got}");
        assert!(!out.join(format!("approval-{run}.txt")).exists());
    }
    assert_eq!(lab.asked(), 2);
    assert!(lab.access.decisions().is_empty());
    fs::write(out.join("release"), "").unwrap();
    wait_for_exit(script);
}

/// R5-1, the reviewer's case: the user said yes to a script, which keeps
/// running. A job's script has WMI start a process outside its job, which
/// starts the binary naming that script as its parent. The binary has no
/// approval: it is asked again (and, unanswered, given nothing), though
/// the system reports the approved script as what started it.
#[cfg(windows)]
#[tokio::test]
async fn a_binary_started_under_an_approved_scripts_name_is_asked_again() {
    // Yes to the first question only.
    let lab = Lab::answering(|index| (index == 0).then_some(true));
    let cli = lab.cli();
    let by_hand = lab.temp.path().join("by-hand");
    let script = lab.by_hand(&by_hand, &cli, 1);
    read_when_there(&by_hand.join("ready.txt"));
    assert_eq!(
        fs::read_to_string(by_hand.join("answers-0.txt")).unwrap(),
        "given lab-user"
    );

    let out = lab.temp.path().join("job");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("caller.pid"), script.id().to_string()).unwrap();
    let mut job = lab.start("spoof", &out, Some(&cli));
    finish(&mut job).await;
    let spoofed = read_when_there(&out.join("spoof.txt"));
    assert!(spoofed.starts_with("Ok("), "{spoofed}");
    let got = read_when_there(&out.join("answers.txt"));
    assert!(got.starts_with("refused"), "{got}");
    let questions = lab.questions.lock().unwrap().clone();
    assert_eq!(questions.len(), 2, "{questions:?}");
    // What the system reports, shown and not trusted.
    assert_eq!(questions[1].caller_process, Some(script.id()));

    fs::write(by_hand.join("release"), "").unwrap();
    wait_for_exit(script);
}

/// A job's own process that shows a valid approval gets only its job's
/// logins, and is handed none: the job's grant decides.
#[cfg(any(windows, target_os = "linux"))]
#[tokio::test]
async fn a_jobs_process_showing_an_approval_gets_only_its_jobs_logins() {
    let lab = Lab::new(Some(true));
    // The user said yes to this test (outside every job).
    let asking = AgentStore::connect_with(&AgentEndpoint::for_data_folder(&lab.data()), None)
        .unwrap()
        .unwrap();
    assert!(asking.get(SCOPE, "other").unwrap().is_some());
    let approval = asking.received_approval().unwrap();
    assert_eq!(lab.asked(), 1);

    let out = lab.temp.path().join("job");
    let mut job = lab.start_with(
        "inside",
        &out,
        None,
        &[
            (JOB_APPROVAL_VARIABLE, approval.as_str()),
            (NAMES_VARIABLE, "other;lab"),
        ],
    );
    let report = finish(&mut job).await;
    assert_eq!(
        report.hosts[0].state,
        HostState::Done,
        "{}",
        report.hosts[0].output
    );
    let got = read_when_there(&out.join("answers.txt"));
    let lines: Vec<&str> = got.lines().collect();
    assert!(lines[0].starts_with("refused"), "{got}");
    assert!(
        lines[0].contains("not the profile of one of the job's hosts"),
        "{got}"
    );
    assert_eq!(lines[1], "given lab-user");
    assert_eq!(read_when_there(&out.join("received.txt")), "no");
    assert_eq!(lab.asked(), 1);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancelling_the_job_ends_a_process_that_left_its_group() {
    let lab = Lab::new(None);
    let out = lab.temp.path().join("job");
    let mut job = lab.start("sleeper", &out, None);
    let pid: u32 = read_when_there(&out.join("sleeper.pid")).parse().unwrap();
    assert!(processes::running(pid));
    job.cancel();
    let report = finish(&mut job).await;
    assert_eq!(report.hosts[0].state, HostState::Cancelled);
    let left = processes::wait_gone(&[pid], Duration::from_secs(10));
    assert!(left.is_empty(), "the escaped process {pid} still runs");
}
