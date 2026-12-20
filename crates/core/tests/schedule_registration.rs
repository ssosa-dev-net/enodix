//! Schedules registered with the system's scheduler (#329): what Task
//! Scheduler and systemd are given (quoted and escaped so that no name,
//! folder or filter changes what runs), the relay's token, keeping and
//! removing schedules, the start's check, and when one is next due across
//! the clock's changes.
//!
//! Nothing here touches the real Task Scheduler or the user's systemd: the
//! scheduler is `support::schedule::MemoryScheduler`, or a folder.

mod support;

use std::path::PathBuf;

use chrono::{DateTime, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, TimeZone};
use enodix_core::inventory::Limit;
use enodix_core::schedule::{
    next_due, read_relay_token, relay_token, scheduling_for, systemd_word, windows_argument,
    xml_text, Day, NewSchedule, RelayRefused, RelayedRun, Runner, RunnerSettings, Schedule,
    ScheduleWhen, ScheduledWork, Scheduling, SchedulingError, SchedulingPlace, TaskDefinition,
    TaskProblem, TimeOfDay, PORTABLE_REFUSED, RELAY_ARGUMENT,
};
use enodix_core::update::InstallKind;
use support::schedule::MemoryScheduler;
use tempfile::TempDir;

/// Values a workspace or a user can give that a command line or a unit
/// file would read as something else.
const AWKWARD_FOLDER: &str = r#"C:\Users\pat %USERNAME% $HOME "q" <a&b> 'x'\"#;
const AWKWARD_JOB: &str = r#"%PATH% & "backup" <now> $(id) ;"#;
const AWKWARD_FILTER: &str = r"50% of $sites\ \\";
const AWKWARD_NAME: &str = r#"Nightly 100% "core" <b>&c \"#;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()
}

fn at(text: &str) -> TimeOfDay {
    text.parse().unwrap()
}

fn digest() -> String {
    "ab".repeat(32)
}

fn windows(relay: &str) -> RunnerSettings {
    RunnerSettings {
        runner: Runner::TaskScheduler {
            relay: PathBuf::from(relay),
        },
        data_folder: None,
        product: "enodix".into(),
    }
}

fn systemd(data_folder: Option<&str>) -> RunnerSettings {
    RunnerSettings {
        runner: Runner::Systemd {
            cli: PathBuf::from("/usr/bin/enodix-cli"),
        },
        data_folder: data_folder.map(PathBuf::from),
        product: "enodix".into(),
    }
}

fn new(name: &str, work: ScheduledWork, limit: Limit) -> NewSchedule {
    NewSchedule {
        id: None,
        name: name.into(),
        work,
        limit,
        when: ScheduleWhen::Daily { at: at("02:00") },
        digest: digest(),
        production: true,
        guarded: false,
        allow_skipped: true,
    }
}

fn job(name: &str) -> ScheduledWork {
    ScheduledWork::SavedJob { name: name.into() }
}

struct Place {
    _data: TempDir,
    folder: PathBuf,
    workspace: PathBuf,
}

fn place() -> Place {
    let data = tempfile::tempdir().unwrap();
    let folder = data.path().join("schedules");
    let workspace = data.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    Place {
        folder,
        workspace,
        _data: data,
    }
}

const WS: &str = "0b8e7c2a-1111-4c4c-9d9d-123456789abc";

fn set(
    scheduling: &Scheduling,
    place: &Place,
    new: NewSchedule,
) -> Result<Schedule, SchedulingError> {
    scheduling.set(
        WS,
        &place.workspace,
        new,
        today(),
        "2026-12-20T10:00:00+01:00",
    )
}

/// How a program built with Microsoft's C runtime splits its command line
/// (the rules `windows_argument` quotes for): blanks separate arguments
/// outside quotes; 2n backslashes before a `"` are n and the quote opens or
/// closes, 2n+1 are n and a literal `"`; other backslashes are literal.
fn split_windows(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut arguments = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t') {
            i += 1;
        }
        if i == chars.len() {
            break;
        }
        let mut argument = String::new();
        let mut quoted = false;
        while i < chars.len() {
            let c = chars[i];
            if c == '\\' {
                let mut n = 0;
                while i < chars.len() && chars[i] == '\\' {
                    n += 1;
                    i += 1;
                }
                if i < chars.len() && chars[i] == '"' {
                    argument.extend(std::iter::repeat_n('\\', n / 2));
                    if n % 2 == 1 {
                        argument.push('"');
                        i += 1;
                    }
                } else {
                    argument.extend(std::iter::repeat_n('\\', n));
                }
                continue;
            }
            if c == '"' {
                quoted = !quoted;
                i += 1;
                continue;
            }
            if !quoted && (c == ' ' || c == '\t') {
                break;
            }
            argument.push(c);
            i += 1;
        }
        arguments.push(argument);
    }
    arguments
}

/// How systemd reads an `ExecStart=` line: `%%` is `%` (any other `%` a
/// specifier), words split on blanks outside double quotes, `\\` and `\"`
/// escapes inside them, then `$$` is `$` (any other `$` a variable).
fn split_systemd(line: &str) -> Vec<String> {
    let mut text = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            assert_eq!(
                chars.next(),
                Some('%'),
                "a lone % would be a specifier: {line}"
            );
        }
        text.push(c);
    }
    let mut words = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.peek() == Some(&' ') {
            chars.next();
        }
        let Some(first) = chars.next() else { break };
        assert_eq!(first, '"', "every word is quoted: {line}");
        let mut word = String::new();
        loop {
            match chars.next().expect("a closing quote") {
                '\\' => word.push(chars.next().expect("an escaped character")),
                '"' => break,
                other => word.push(other),
            }
        }
        let mut unescaped = String::new();
        let mut rest = word.chars();
        while let Some(c) = rest.next() {
            if c == '$' {
                assert_eq!(
                    rest.next(),
                    Some('$'),
                    "a lone $ would be a variable: {line}"
                );
            }
            unescaped.push(c);
        }
        words.push(unescaped);
    }
    words
}

fn xml_element<'a>(xml: &'a str, name: &str) -> &'a str {
    let open = format!("<{name}>");
    let start = xml.find(&open).unwrap() + open.len();
    let end = xml[start..].find(&format!("</{name}>")).unwrap() + start;
    &xml[start..end]
}

fn xml_unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[test]
fn a_windows_argument_comes_back_whole_from_the_command_line() {
    let awkward = [
        "",
        "plain",
        "with space",
        r#"a"quote"#,
        r"trailing\",
        r"trailing two\\",
        r#"\"already\""#,
        r#"C:\Program Files\x\"#,
        "tab\there",
        AWKWARD_FOLDER,
        AWKWARD_JOB,
        AWKWARD_FILTER,
        AWKWARD_NAME,
    ];
    let line: Vec<String> = awkward.iter().map(|text| windows_argument(text)).collect();
    assert_eq!(split_windows(&line.join(" ")), awkward);
    assert_eq!(windows_argument("plain"), "plain");
    assert_eq!(windows_argument(r"end\"), r"end\", "no blank: left alone");
    assert_eq!(windows_argument(r"a b\"), r#""a b\\""#);
}

#[test]
fn a_task_holds_no_name_folder_or_filter_task_scheduler_could_read() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(
        &place.folder,
        windows(r"C:\Users\pat\AppData\Local\enodix\enodix.exe"),
        memory.boxed(),
    );
    let schedule = Schedule {
        workspace: PathBuf::from(AWKWARD_FOLDER),
        ..set(
            &scheduling,
            &place,
            new(
                AWKWARD_NAME.trim(),
                job(AWKWARD_JOB),
                Limit::Filter(AWKWARD_FILTER.into()),
            ),
        )
        .unwrap()
    };
    let task = scheduling.task(&schedule).unwrap();
    let TaskDefinition::TaskXml(xml) = &task.definition else {
        panic!("a task's XML on Windows");
    };
    // Only markup the app wrote: every awkward value is escaped.
    for raw in ["<a&b>", "<now>", "<b>&c", "\"core\""] {
        assert!(!xml.contains(raw), "{raw} is in the XML as it is");
    }
    let command = xml_unescape(xml_element(xml, "Command"));
    assert_eq!(command, r"C:\Users\pat\AppData\Local\enodix\enodix.exe");
    let arguments = xml_unescape(xml_element(xml, "Arguments"));
    assert!(!arguments.contains('%') && !arguments.contains('$'));
    let split = split_windows(&arguments);
    assert_eq!(split.len(), 2);
    assert_eq!(split[0], RELAY_ARGUMENT);
    let relayed = read_relay_token(&split[1]).unwrap();
    assert_eq!(relayed.arguments, schedule.run().arguments().unwrap());
    assert!(relayed
        .arguments
        .contains(&format!("--filter={AWKWARD_FILTER}")));
    assert_eq!(relayed.arguments.last().unwrap(), AWKWARD_JOB);
    assert_eq!(relayed.data_folder, None);
    // The name is shown, escaped, where Task Scheduler expands nothing.
    assert!(xml_unescape(xml_element(xml, "Description")).starts_with(AWKWARD_NAME.trim()));
    assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
    assert!(!xml.contains("Password"));
    assert!(xml.contains(&format!("schedule-fingerprint {}", task.fingerprint)));
    assert!(xml.contains("<StartBoundary>2026-12-20T02:00:00</StartBoundary>"));
}

#[test]
fn an_app_folder_holding_a_percent_is_refused_on_windows() {
    let place = place();
    let scheduling = Scheduling::new(
        &place.folder,
        windows(r"C:\Users\100%off\enodix\enodix.exe"),
        MemoryScheduler::new().boxed(),
    );
    let refused = set(
        &scheduling,
        &place,
        new("Nightly", ScheduledWork::Backup, Limit::All),
    );
    assert!(matches!(
        refused,
        Err(SchedulingError::Task(TaskProblem::Percent(_)))
    ));
    assert!(scheduling.list(WS).unwrap().is_empty(), "nothing kept");
}

#[test]
fn a_systemd_service_runs_the_arguments_as_they_were_given() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(
        &place.folder,
        systemd(Some("/home/pat/100% data/$x \"q\"")),
        memory.boxed(),
    );
    let schedule = Schedule {
        workspace: PathBuf::from("/home/pat/work %h $HOME \"q\" \\ ;"),
        ..set(
            &scheduling,
            &place,
            new(
                AWKWARD_NAME.trim(),
                job(AWKWARD_JOB),
                Limit::Folder(AWKWARD_FILTER.into()),
            ),
        )
        .unwrap()
    };
    let task = scheduling.task(&schedule).unwrap();
    let TaskDefinition::Systemd { service, timer } = &task.definition else {
        panic!("systemd units on Linux");
    };
    let exec = service
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="))
        .unwrap();
    let words = split_systemd(exec);
    assert_eq!(words[0], "/usr/bin/enodix-cli");
    assert_eq!(words[1..], schedule.run().arguments().unwrap()[..]);
    let environment = service
        .lines()
        .find_map(|line| line.strip_prefix("Environment="))
        .unwrap();
    // No `$` is expanded in an assignment: it stays as it is.
    assert_eq!(
        split_systemd(&environment.replace('$', "$$")),
        ["ENODIX_DATA_DIR=/home/pat/100% data/$x \"q\""]
    );
    assert!(environment.contains("/$x"));
    // The units' names and descriptions come from the id: what the user
    // typed is only in ExecStart's words.
    for unit in [service, timer] {
        let outside: String = unit
            .lines()
            .filter(|line| !line.starts_with("ExecStart="))
            .collect();
        assert!(
            !outside.contains("Nightly") && !outside.contains("PATH"),
            "{unit}"
        );
        assert!(unit.contains(&format!("Description=enodix schedule {}", schedule.id)));
    }
    assert!(timer.contains("OnCalendar=*-*-* 02:00:00"));
    assert!(timer.contains(&format!("Unit=enodix-schedule-{}.service", schedule.id)));
    assert!(timer.contains("WantedBy=timers.target"));

    // Without a data folder of its own, none is passed on.
    let plain = Scheduling::new(&place.folder, systemd(None), MemoryScheduler::new().boxed());
    let TaskDefinition::Systemd { service, .. } = plain.task(&schedule).unwrap().definition else {
        panic!();
    };
    assert!(service.contains("UnsetEnvironment=ENODIX_DATA_DIR"));
    assert!(matches!(
        systemd_word("new\nline"),
        Err(TaskProblem::Control(_))
    ));
}

#[test]
fn the_relay_starts_only_a_scheduled_run() {
    let packed = |arguments: &[&str]| {
        relay_token(&RelayedRun {
            arguments: arguments.iter().map(|text| text.to_string()).collect(),
            data_folder: None,
        })
    };
    let scheduled = [
        "backup",
        "--scheduled=Nightly",
        "--expect-digest=ab",
        "--",
        "C:\\ws",
    ];
    assert!(read_relay_token(&packed(&scheduled)).is_ok());
    let token = packed(&scheduled);
    assert!(token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    for refused in [
        &["clear-keychain", "--yes"][..],
        &["run", "--", "ws", "job"],
        &["run", "--scheduled=x", "--", "ws", "job"],
        &[
            "credentials",
            "--scheduled=x",
            "--expect-digest=ab",
            "ws",
            "host",
        ],
        // The switch after the end of the options is a value, not a switch.
        &["backup", "--", "--scheduled=x", "--expect-digest=ab"],
        &[],
    ] {
        assert_eq!(
            read_relay_token(&packed(refused)),
            Err(RelayRefused::NotScheduled),
            "{refused:?}"
        );
    }
    for bad in ["", "%PATH%", "not base64!", &"A".repeat(70_000)] {
        assert_eq!(read_relay_token(bad), Err(RelayRefused::Token));
    }
    assert_eq!(xml_text("<a & 'b'>"), "&lt;a &amp; &apos;b&apos;&gt;");
}

#[test]
fn a_schedule_is_kept_by_workspace_id_and_registered() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let schedule = set(
        &scheduling,
        &place,
        new("Nightly", job("Save configs"), Limit::All),
    )
    .unwrap();
    assert_eq!(
        scheduling.list(WS).unwrap(),
        std::slice::from_ref(&schedule)
    );
    assert!(place.folder.join(format!("{WS}.yaml")).is_file());
    assert_eq!(memory.tasks().keys().collect::<Vec<_>>(), [&schedule.id]);
    assert_eq!(schedule.since, "2026-12-20");
    assert_eq!(schedule.workspace, place.workspace);

    // Names are the workspace's own, ignoring case.
    assert_eq!(
        set(
            &scheduling,
            &place,
            new("NIGHTLY", ScheduledWork::Backup, Limit::All)
        ),
        Err(SchedulingError::NameTaken("NIGHTLY".into()))
    );
    // A change keeps its id and registers over the task.
    let mut change = new("Nightly", job("Save configs"), Limit::All);
    change.id = Some(schedule.id.clone());
    change.when = ScheduleWhen::EveryHours {
        hours: 6,
        from: at("01:00"),
    };
    let changed = set(&scheduling, &place, change).unwrap();
    assert_eq!(changed.id, schedule.id);
    assert_eq!(scheduling.list(WS).unwrap().len(), 1);
    assert_eq!(
        memory.calls(),
        [format!("+{}", schedule.id), format!("+{}", schedule.id)]
    );

    // What the binary would not take is refused before anything is kept.
    let mut blank = new("  ", ScheduledWork::Backup, Limit::All);
    assert!(matches!(
        set(&scheduling, &place, blank.clone()),
        Err(SchedulingError::Invalid(_))
    ));
    blank.name = "Weekly".into();
    blank.when = ScheduleWhen::Weekly {
        days: Vec::new(),
        at: at("02:00"),
    };
    assert!(matches!(
        set(&scheduling, &place, blank.clone()),
        Err(SchedulingError::Invalid(_))
    ));
    blank.when = ScheduleWhen::Weekly {
        days: vec![Day::Mon],
        at: at("02:00"),
    };
    blank.digest = String::new();
    assert!(matches!(
        set(&scheduling, &place, blank),
        Err(SchedulingError::Invalid(_))
    ));
    assert_eq!(
        scheduling.set(
            "../elsewhere",
            &place.workspace,
            new("x", ScheduledWork::Backup, Limit::All),
            today(),
            ""
        ),
        Err(SchedulingError::Store(
            enodix_core::schedule::StoreError::WorkspaceId("../elsewhere".into())
        ))
    );
}

#[test]
fn a_schedule_the_system_refuses_is_not_kept_and_says_why() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let kept = set(
        &scheduling,
        &place,
        new("Kept", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    memory.refuse_registering(Some("Access is denied."));
    let refused = set(
        &scheduling,
        &place,
        new("Refused", ScheduledWork::Backup, Limit::All),
    );
    assert_eq!(
        refused,
        Err(SchedulingError::Register {
            name: "Refused".into(),
            reason: "Access is denied.".into()
        })
    );
    assert_eq!(scheduling.list(WS).unwrap(), [kept]);
    assert!(refused
        .unwrap_err()
        .to_string()
        .contains("Access is denied."));
}

#[test]
fn removing_a_schedule_removes_its_task_and_a_refusal_is_said_then_put_right() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let one = set(
        &scheduling,
        &place,
        new("One", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    let two = set(
        &scheduling,
        &place,
        new("Two", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    scheduling.remove(WS, &one.id).unwrap();
    assert_eq!(memory.tasks().keys().collect::<Vec<_>>(), [&two.id]);
    assert_eq!(
        scheduling.remove(WS, &one.id),
        Err(SchedulingError::NoSuchSchedule)
    );

    memory.refuse_removing(Some("busy"));
    let refused = scheduling.remove(WS, &two.id).unwrap_err();
    assert!(matches!(refused, SchedulingError::Unregister { .. }));
    assert!(refused.to_string().contains("busy"));
    assert!(
        scheduling.list(WS).unwrap().is_empty(),
        "the schedule itself is gone"
    );
    assert!(
        memory.tasks().contains_key(&two.id),
        "its task is still there"
    );

    // The next start's check removes it.
    memory.refuse_removing(None);
    let found = scheduling.reconcile();
    assert_eq!(found.removed, std::slice::from_ref(&two.id));
    assert!(memory.tasks().is_empty());
    assert!(scheduling.reconcile().is_empty(), "nothing left to do");
}

#[test]
fn a_deleted_or_renamed_job_and_a_forgotten_workspace_take_their_schedules_along() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let backup = set(
        &scheduling,
        &place,
        new("Backup", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    let first = set(
        &scheduling,
        &place,
        new("First", job("Save configs"), Limit::All),
    )
    .unwrap();
    let second = set(
        &scheduling,
        &place,
        new("Second", job("save CONFIGS"), Limit::All),
    )
    .unwrap();
    let other = set(
        &scheduling,
        &place,
        new("Other", job("Other job"), Limit::All),
    )
    .unwrap();

    let renamed = scheduling
        .rename_job(WS, "Save Configs", "Configs")
        .unwrap();
    assert_eq!(renamed.len(), 2);
    for schedule in scheduling.list(WS).unwrap() {
        if schedule.id == first.id || schedule.id == second.id {
            assert_eq!(schedule.job(), Some("Configs"));
            let task = &memory.tasks()[&schedule.id];
            let TaskDefinition::Systemd { service, .. } = &task.definition else {
                panic!()
            };
            assert!(
                service.contains("\"Configs\"\n"),
                "registered again: {service}"
            );
        }
    }

    let gone = scheduling.remove_job(WS, "configs").unwrap();
    assert_eq!(gone.len(), 2);
    let left: Vec<String> = scheduling
        .list(WS)
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(left, [backup.id.clone(), other.id.clone()]);
    assert!(!memory.tasks().contains_key(&first.id));

    // The workspace is opened from another folder: its schedules follow.
    let moved = place.workspace.with_file_name("moved");
    let followed = scheduling.follow_workspace(WS, &moved).unwrap();
    assert_eq!(followed.len(), 2);
    assert!(scheduling.follow_workspace(WS, &moved).unwrap().is_empty());
    let TaskDefinition::Systemd { service, .. } = &memory.tasks()[&backup.id].definition else {
        panic!()
    };
    assert!(service.contains(&systemd_word(&moved.display().to_string()).unwrap()));
    assert!(scheduling
        .remove_workspace(&place.workspace)
        .unwrap()
        .is_empty());

    let gone = scheduling.remove_workspace(&moved).unwrap();
    assert_eq!(gone.len(), 2);
    assert!(memory.tasks().is_empty());
    assert!(scheduling.store().all().0.is_empty());
}

#[test]
fn the_start_puts_back_a_task_that_is_gone_and_one_that_is_out_of_date() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let gone = set(
        &scheduling,
        &place,
        new("Gone", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    let kept = set(
        &scheduling,
        &place,
        new("Kept", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    memory.drop_task(&gone.id);
    let found = scheduling.reconcile();
    assert_eq!(found.registered_again.len(), 1);
    assert_eq!(found.registered_again[0].name, "Gone");
    assert_eq!(found.registered_again[0].workspace, WS);
    assert!(found.updated.is_empty() && found.removed.is_empty() && found.failed.is_empty());
    assert!(memory.tasks().contains_key(&gone.id));

    // The app moved: the same schedules run the binary from its new place.
    let moved = Scheduling::new(
        &place.folder,
        RunnerSettings {
            runner: Runner::Systemd {
                cli: PathBuf::from("/opt/enodix/enodix-cli"),
            },
            ..systemd(None)
        },
        memory.boxed(),
    );
    let found = moved.reconcile();
    let mut updated: Vec<String> = found.updated.iter().map(|note| note.id.clone()).collect();
    updated.sort();
    let mut expected = vec![gone.id.clone(), kept.id.clone()];
    expected.sort();
    assert_eq!(updated, expected);
    let TaskDefinition::Systemd { service, .. } = &memory.tasks()[&kept.id].definition else {
        panic!()
    };
    assert!(service.contains("/opt/enodix/enodix-cli"));

    // The workspace's folder went: said, left as it is.
    std::fs::remove_dir_all(&place.workspace).unwrap();
    let found = moved.reconcile();
    assert_eq!(found.workspace_gone.len(), 2);
    assert_eq!(moved.list(WS).unwrap().len(), 2);

    // A registration that fails is said.
    memory.drop_task(&kept.id);
    memory.refuse_registering(Some("no systemd"));
    let found = moved.reconcile();
    assert_eq!(found.failed.len(), 1);
    assert_eq!(found.failed[0].name, "Kept");
    assert_eq!(found.failed[0].reason, "no systemd");
}

#[test]
fn uninstalling_removes_every_task_and_keeps_the_schedules() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    set(
        &scheduling,
        &place,
        new("One", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    set(
        &scheduling,
        &place,
        new("Two", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    assert_eq!(scheduling.unregister_all().unwrap().len(), 2);
    assert!(memory.tasks().is_empty());
    assert_eq!(scheduling.list(WS).unwrap().len(), 2);
    // Installed again, the first start registers them again.
    assert_eq!(scheduling.reconcile().registered_again.len(), 2);
    assert_eq!(memory.tasks().len(), 2);
}

#[test]
fn a_portable_copy_and_macos_cannot_set_a_schedule_and_a_test_run_writes_to_a_folder() {
    let data = tempfile::tempdir().unwrap();
    let workspace = data.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();
    let place = |install, smoke: Option<PathBuf>| SchedulingPlace {
        local_folder: data.path().to_path_buf(),
        program: data.path().join("enodix.exe"),
        cli: data.path().join("enodix-cli"),
        install,
        data_folder: None,
        product: "enodix".into(),
        smoke_folder: smoke,
    };
    let portable = scheduling_for(place(InstallKind::Portable, None));
    if cfg!(target_os = "macos") {
        assert!(portable.refused().unwrap().contains("macOS"));
    } else {
        assert_eq!(portable.refused(), Some(PORTABLE_REFUSED));
    }
    let refused = portable.set(
        WS,
        &workspace,
        new("Nightly", ScheduledWork::Backup, Limit::All),
        today(),
        "",
    );
    assert!(matches!(refused, Err(SchedulingError::Unavailable(_))));
    assert!(portable.reconcile().is_empty());

    let tasks = data.path().join("smoke-tasks");
    let smoke = scheduling_for(place(InstallKind::Portable, Some(tasks.clone())));
    assert_eq!(smoke.refused(), None);
    let schedule = smoke
        .set(
            WS,
            &workspace,
            new("Nightly", ScheduledWork::Backup, Limit::All),
            today(),
            "",
        )
        .unwrap();
    let written: Vec<PathBuf> = std::fs::read_dir(&tasks)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(!written.is_empty());
    assert!(written
        .iter()
        .all(|file| file.file_stem().unwrap() == schedule.id.as_str()));
    assert!(
        smoke.reconcile().is_empty(),
        "what is written is found again"
    );
    smoke.remove(WS, &schedule.id).unwrap();
    assert_eq!(std::fs::read_dir(&tasks).unwrap().count(), 0);
}

/// A time zone whose clock moves as most of Europe's does in 2027: forward
/// from 02:00 to 03:00 on 28 March, back from 03:00 to 02:00 on 31
/// October.
#[derive(Debug, Clone, Copy)]
struct Europe;

fn winter() -> FixedOffset {
    FixedOffset::east_opt(3600).unwrap()
}

fn summer() -> FixedOffset {
    FixedOffset::east_opt(7200).unwrap()
}

fn clock(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
}

impl TimeZone for Europe {
    type Offset = FixedOffset;

    fn from_offset(_: &FixedOffset) -> Self {
        Europe
    }

    fn offset_from_local_date(&self, _: &NaiveDate) -> LocalResult<FixedOffset> {
        LocalResult::Single(winter())
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
        let (gap, back) = (clock("2027-03-28 02:00"), clock("2027-10-31 02:00"));
        let hour = chrono::Duration::hours(1);
        if *local < gap || *local >= back + hour {
            LocalResult::Single(winter())
        } else if *local < gap + hour {
            LocalResult::None
        } else if *local < back {
            LocalResult::Single(summer())
        } else {
            LocalResult::Ambiguous(summer(), winter())
        }
    }

    fn offset_from_utc_date(&self, _: &NaiveDate) -> FixedOffset {
        winter()
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
        if *utc >= clock("2027-03-28 01:00") && *utc < clock("2027-10-31 01:00") {
            summer()
        } else {
            winter()
        }
    }
}

fn now(text: &str) -> DateTime<Europe> {
    Europe.from_local_datetime(&clock(text)).single().unwrap()
}

#[test]
fn the_next_due_time_says_when_the_clock_skips_it_and_takes_the_first_of_two() {
    let nightly = ScheduleWhen::Daily { at: at("02:30") };
    let ordinary = next_due(&nightly, &now("2026-12-20 10:00")).unwrap();
    assert_eq!(ordinary.clock, "2026-12-21 02:30");
    assert_eq!(ordinary.at.as_deref(), Some("2026-12-21T02:30:00+01:00"));
    assert!(!ordinary.skipped);

    let skipped = next_due(&nightly, &now("2027-03-27 12:00")).unwrap();
    assert_eq!(skipped.clock, "2027-03-28 02:30");
    assert_eq!(skipped.at, None);
    assert!(skipped.skipped);

    let twice = next_due(&nightly, &now("2027-10-30 12:00")).unwrap();
    assert_eq!(twice.clock, "2027-10-31 02:30");
    assert_eq!(
        twice.at.as_deref(),
        Some("2027-10-31T02:30:00+02:00"),
        "the earlier of the two"
    );
    let none = ScheduleWhen::EveryHours {
        hours: 0,
        from: at("00:00"),
    };
    assert_eq!(next_due(&none, &now("2026-12-20 10:00")), None);
}

/// The real Task Scheduler takes the task's XML (awkward values and all),
/// shows back its fingerprint, and removes it. It registers a real task
/// for this user, in a folder named `enodix-test-<random>`, and removes
/// the task and the folder again, so it is ignored: run it by hand,
/// `cargo nextest run -p enodix-core --test schedule_registration
/// --run-ignored only task_scheduler`.
#[cfg(windows)]
#[test]
#[ignore = "registers a real task with Task Scheduler (and removes it)"]
fn task_scheduler_takes_the_task_and_removes_it() {
    use enodix_core::schedule::TaskScheduler;
    let place = place();
    let mut random = [0u8; 6];
    getrandom::fill(&mut random).unwrap();
    let product = format!(
        "enodix-test-{}",
        random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let relay = std::env::current_exe().unwrap();
    let settings = RunnerSettings {
        runner: Runner::TaskScheduler { relay },
        data_folder: Some(PathBuf::from(AWKWARD_FOLDER)),
        product: product.clone(),
    };
    let scheduler = TaskScheduler::new(&product, place.folder.join("scratch"));
    let scheduling = Scheduling::new(&place.folder, settings, Box::new(scheduler.clone()));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let schedule = set(
            &scheduling,
            &place,
            new(
                AWKWARD_NAME.trim(),
                job(AWKWARD_JOB),
                Limit::Filter(AWKWARD_FILTER.into()),
            ),
        )
        .unwrap();
        let task = scheduling.task(&schedule).unwrap();
        use enodix_core::schedule::SystemScheduler;
        assert_eq!(
            scheduler.fingerprint(&schedule.id).unwrap(),
            Some(task.fingerprint.clone())
        );
        assert!(scheduling.reconcile().is_empty());
        scheduling.remove(WS, &schedule.id).unwrap();
        assert_eq!(scheduler.fingerprint(&schedule.id).unwrap(), None);
    }));
    let _ = scheduling.unregister_all();
    // schtasks cannot remove a folder: Task Scheduler's own object can.
    let _ = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "$s = New-Object -ComObject Schedule.Service; $s.Connect(); \
                 $s.GetFolder('\\').DeleteFolder('{product}', 0)"
            ),
        ])
        .status();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}
