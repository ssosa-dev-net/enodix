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
    is_schedule_id, next_due, read_relay_token, relay_token, schedule_folder, scheduling_for,
    systemd_word, windows_argument, xml_text, Day, FolderScheduler, NewSchedule, RelayRefused,
    RelayedRun, Runner, RunnerSettings, Schedule, ScheduleFolder, ScheduleWhen, ScheduledWork,
    Scheduling, SchedulingError, SchedulingPlace, StoreError, SystemScheduler, SystemdUser,
    TaskDefinition, TaskProblem, TaskScheduler, TaskUser, TimeOfDay, PORTABLE_REFUSED,
    REGISTERED_FILE, RELAY_ARGUMENT,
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
    // With no `--due`: Task Scheduler starts none late, and lets the user
    // start one by hand.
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
    // Its arguments, and when it is due: systemd starts a missed one late.
    let mut arguments = schedule.run().arguments().unwrap();
    arguments.insert(1, "--due=02:00".into());
    assert_eq!(words[1..], arguments[..]);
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
        .rename_job(WS, &place.workspace, "Save Configs", "Configs")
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

    let gone = scheduling
        .remove_job(WS, &place.workspace, "configs")
        .unwrap();
    assert_eq!(gone.len(), 2);
    let left: Vec<String> = scheduling
        .list(WS)
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(left, [backup.id.clone(), other.id.clone()]);
    assert!(!memory.tasks().contains_key(&first.id));

    // The workspace was moved (its old folder holds no workspace now): the
    // user moves its schedules to where it is open from now.
    let moved = place.workspace.with_file_name("moved");
    std::fs::create_dir_all(&moved).unwrap();
    with_jobs(&moved, &["Other job"]);
    for id in [&backup.id, &other.id] {
        assert_eq!(
            scheduling.move_here(WS, id, &moved).unwrap().workspace,
            moved
        );
    }
    let calls = memory.calls().len();
    assert_eq!(
        scheduling
            .move_here(WS, &backup.id, &moved)
            .unwrap()
            .workspace,
        moved,
        "already there"
    );
    assert_eq!(memory.calls().len(), calls, "nothing registered again");
    assert_eq!(
        scheduling.move_here(WS, "0123456789abcdef", &moved),
        Err(SchedulingError::NoSuchSchedule)
    );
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

/// The data folder is then as it was before the app was installed: anything
/// in it would count as data, and keep an older version's from being moved.
#[test]
fn uninstalling_leaves_nothing_where_nothing_is_scheduled() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    assert_eq!(scheduling.unregister_all().unwrap(), Vec::<String>::new());
    assert!(!place.folder.exists());

    let set = set(
        &scheduling,
        &place,
        new("One", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    // A record of an earlier build goes too, never the schedules beside it.
    let record = place.folder.join(REGISTERED_FILE);
    assert!(record.exists());
    scheduling.unregister_all().unwrap();
    assert!(!record.exists());
    assert_eq!(scheduling.list(WS).unwrap(), [set]);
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

/// Gives the workspace in `folder` the saved jobs `names` (each running
/// one snippet on every host).
fn with_jobs(folder: &std::path::Path, names: &[&str]) {
    std::fs::write(folder.join("_snippets.yaml"), "Show: show version\n").unwrap();
    let jobs: String = names
        .iter()
        .map(|name| format!("{name}:\n  snippet: Show\n  folder: ''\n"))
        .collect();
    std::fs::write(folder.join("_jobs.yaml"), jobs).unwrap();
}

/// A folder holding a workspace of the id `id` (a copy, another clone).
fn copy_of(parent: &std::path::Path, name: &str, id: &str) -> PathBuf {
    let folder = parent.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("_workspace.yaml"), format!("id: {id}\n")).unwrap();
    folder
}

#[test]
fn opening_another_copy_of_a_workspace_leaves_its_schedules_where_they_were_set() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let parent = place.workspace.parent().unwrap().to_path_buf();
    let mine = copy_of(&parent, "mine", WS);
    let theirs = copy_of(&parent, "theirs", WS);
    let set_in = |folder: &PathBuf, new: NewSchedule| {
        scheduling
            .set(WS, folder, new, today(), "2026-12-20T10:00:00+01:00")
            .unwrap()
    };
    let nightly = set_in(&mine, new("Nightly", job("Save configs"), Limit::All));
    let file = place.folder.join(format!("{WS}.yaml"));
    let kept = std::fs::read(&file).unwrap();
    let tasks = memory.tasks();
    let calls = memory.calls();

    // Seen from the other copy: listed as another folder's, and nothing
    // that copy does moves or changes it.
    let listed = scheduling.list(WS).unwrap();
    assert_eq!(listed, std::slice::from_ref(&nightly));
    assert_eq!(
        schedule_folder(&listed[0], WS, &theirs),
        ScheduleFolder::Other
    );
    assert_eq!(schedule_folder(&listed[0], WS, &mine), ScheduleFolder::Here);
    let refused = scheduling.move_here(WS, &nightly.id, &theirs).unwrap_err();
    assert!(matches!(refused, SchedulingError::OtherFolder { .. }));
    assert!(refused.to_string().contains(&mine.display().to_string()));
    assert!(scheduling
        .rename_job(WS, &theirs, "Save configs", "Renamed")
        .unwrap()
        .is_empty());
    assert!(scheduling
        .remove_job(WS, &theirs, "Save configs")
        .unwrap()
        .is_empty());
    let mut change = new("Nightly", ScheduledWork::Backup, Limit::All);
    change.id = Some(nightly.id.clone());
    assert!(matches!(
        scheduling.set(WS, &theirs, change, today(), ""),
        Err(SchedulingError::OtherFolder { .. })
    ));
    assert!(scheduling.remove_workspace(&theirs).unwrap().is_empty());
    assert_eq!(std::fs::read(&file).unwrap(), kept, "the file is as it was");
    assert_eq!(memory.tasks(), tasks);
    assert_eq!(memory.calls(), calls, "nothing registered or removed");

    // The other copy can have schedules of its own, beside it.
    let theirs_too = set_in(&theirs, new("Weekly", ScheduledWork::Backup, Limit::All));
    assert_eq!(scheduling.list(WS).unwrap().len(), 2);
    assert_eq!(
        scheduling.list(WS).unwrap()[0].workspace,
        mine,
        "still where it was set"
    );

    // Once the first copy's folder holds another workspace (or none), the
    // user can move its schedule to where the workspace is open now.
    std::fs::write(mine.join("_workspace.yaml"), "id: another-workspace\n").unwrap();
    with_jobs(&theirs, &["Save configs"]);
    assert_eq!(
        schedule_folder(&scheduling.list(WS).unwrap()[0], WS, &theirs),
        ScheduleFolder::Left
    );
    let moved = scheduling.move_here(WS, &nightly.id, &theirs).unwrap();
    assert_eq!(moved.workspace, theirs);
    assert_eq!(
        memory.calls().last().unwrap(),
        &format!("+{}", nightly.id),
        "registered again"
    );
    assert_eq!(scheduling.list(WS).unwrap()[1], theirs_too);
}

#[test]
fn a_file_that_cannot_be_read_is_never_written_over_and_its_tasks_stay() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let kept = set(
        &scheduling,
        &place,
        new("Kept", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    let other = scheduling
        .set(
            "other-workspace",
            &place.workspace,
            new("Other", ScheduledWork::Backup, Limit::All),
            today(),
            "",
        )
        .unwrap();
    assert_eq!(memory.tasks().len(), 2);

    // Another workspace's file is damaged: its schedule's task stays, the
    // file is left as it is, and the start says so.
    let damaged = place.folder.join("other-workspace.yaml");
    std::fs::write(&damaged, "format: 1\nschedules: [ {").unwrap();
    let found = scheduling.reconcile();
    assert!(memory.tasks().contains_key(&other.id), "{found:?}");
    assert!(found.removed.is_empty());
    assert_eq!(found.failed.len(), 1);
    assert!(found.failed[0].reason.contains("other-workspace.yaml"));
    assert_eq!(
        std::fs::read_to_string(&damaged).unwrap(),
        "format: 1\nschedules: [ {"
    );
    assert!(scheduling.store().registered().unwrap().contains(&other.id));

    // A newer version's file likewise.
    let newer = "format: 2\nschedules: []\nsomething: new\n";
    std::fs::write(&damaged, newer).unwrap();
    assert!(matches!(
        scheduling.list("other-workspace"),
        Err(SchedulingError::Store(StoreError::Newer { format: 2, .. }))
    ));
    assert!(matches!(
        scheduling.remove("other-workspace", &other.id),
        Err(SchedulingError::Store(StoreError::Newer { .. }))
    ));
    let found = scheduling.reconcile();
    assert!(found.removed.is_empty());
    assert!(memory.tasks().contains_key(&other.id));
    assert_eq!(std::fs::read_to_string(&damaged).unwrap(), newer);

    // The record itself cannot be read: no task is removed, the record is
    // left as it is, setting a schedule still works.
    std::fs::remove_file(&damaged).unwrap();
    let record = place.folder.join(REGISTERED_FILE);
    std::fs::write(&record, "tasks: {").unwrap();
    let found = scheduling.reconcile();
    assert!(found.removed.is_empty(), "{found:?}");
    assert!(memory.tasks().contains_key(&other.id));
    assert!(found
        .failed
        .iter()
        .any(|failure| failure.reason.contains(REGISTERED_FILE)));
    set(
        &scheduling,
        &place,
        new("Another", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    scheduling.remove(WS, &kept.id).unwrap();
    assert_eq!(std::fs::read_to_string(&record).unwrap(), "tasks: {");
    let _ = scheduling.unregister_all();
    assert_eq!(std::fs::read_to_string(&record).unwrap(), "tasks: {");
    std::fs::write(&record, "format: 9\ntasks: []\n").unwrap();
    assert!(matches!(
        scheduling.store().registered(),
        Err(StoreError::Newer { format: 9, .. })
    ));
    let _ = scheduling.reconcile();
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        "format: 9\ntasks: []\n"
    );
}

/// Ids a schedules file or the record could hold that would name a task
/// or a unit file outside the app's own.
const BAD_IDS: [&str; 3] = [
    r"..\..\0123456789",
    "../../0123456789ab",
    "0123456789abcde/",
];

#[test]
fn an_id_the_app_does_not_write_never_reaches_the_scheduler() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let good = set(
        &scheduling,
        &place,
        new("Good", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    let text = std::fs::read_to_string(place.folder.join(format!("{WS}.yaml"))).unwrap();
    for (index, bad) in BAD_IDS.iter().enumerate() {
        let tampered = text.replace(&good.id, bad);
        let workspace = format!("tampered-{index}");
        std::fs::write(place.folder.join(format!("{workspace}.yaml")), &tampered).unwrap();
        assert!(matches!(
            scheduling.list(&workspace),
            Err(SchedulingError::Store(StoreError::Read { .. }))
        ));
        assert!(scheduling.remove(&workspace, bad).is_err());
        assert!(scheduling
            .remove_job(&workspace, &place.workspace, "x")
            .is_err());
    }
    let (all, errors) = scheduling.store().all();
    assert_eq!(all.len(), 1);
    assert_eq!(errors.len(), BAD_IDS.len());
    std::fs::write(
        place.folder.join(REGISTERED_FILE),
        format!(
            "format: 1\ntasks:\n{}  - {}\n",
            BAD_IDS
                .iter()
                .map(|bad| format!("  - '{bad}'\n"))
                .collect::<String>(),
            good.id
        ),
    )
    .unwrap();
    assert_eq!(
        scheduling.store().registered().unwrap(),
        std::slice::from_ref(&good.id)
    );
    assert!(scheduling.remove_workspace(&place.workspace).is_err());
    let _ = scheduling.reconcile();
    assert_eq!(
        scheduling.unregister_all().unwrap(),
        std::slice::from_ref(&good.id)
    );
    for call in memory.calls() {
        assert!(is_schedule_id(&call[1..]), "{call}");
    }

    // The schedulers refuse such an id themselves too.
    let outside = place.folder.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("0123456789ab.xml"), "kept").unwrap();
    let tasks = place.folder.join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    let folder = FolderScheduler::new(&tasks);
    let units = SystemdUser::new("enodix", &tasks);
    for bad in BAD_IDS.iter().chain(&["../outside/0123456789ab"]) {
        assert!(folder.unregister(bad).is_err());
        assert!(folder.fingerprint(bad).is_err());
        assert!(units.unregister(bad).is_err());
        assert!(units.fingerprint(bad).is_err());
    }
    assert_eq!(
        std::fs::read_to_string(outside.join("0123456789ab.xml")).unwrap(),
        "kept"
    );
}

#[test]
fn a_relative_data_folder_is_refused_for_either_scheduler_and_made_whole_by_the_app() {
    let place = place();
    for settings in [
        RunnerSettings {
            data_folder: Some(PathBuf::from("data")),
            ..windows(r"C:\Program Files\enodix\enodix.exe")
        },
        systemd(Some("data")),
        systemd(Some(r"data\x")),
    ] {
        let scheduling = Scheduling::new(&place.folder, settings, MemoryScheduler::new().boxed());
        assert!(matches!(
            set(
                &scheduling,
                &place,
                new("Nightly", ScheduledWork::Backup, Limit::All)
            ),
            Err(SchedulingError::Task(TaskProblem::NotAbsolute(_)))
        ));
    }
    let full = RunnerSettings {
        data_folder: Some(PathBuf::from(r"C:\Users\pat\data")),
        ..windows(r"C:\Program Files\enodix\enodix.exe")
    };
    let scheduling = Scheduling::new(&place.folder, full, MemoryScheduler::new().boxed());
    set(
        &scheduling,
        &place,
        new("Nightly", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();

    // The app makes a relative data folder whole, from where it runs.
    let data = tempfile::tempdir().unwrap();
    let smoke = scheduling_for(SchedulingPlace {
        local_folder: data.path().to_path_buf(),
        program: data.path().join("enodix.exe"),
        cli: data.path().join("enodix-cli"),
        install: InstallKind::Installed,
        data_folder: Some(PathBuf::from("relative-data")),
        product: "enodix".into(),
        smoke_folder: Some(data.path().join("tasks")),
    });
    let schedule = smoke
        .set(
            WS,
            &place.workspace,
            new("Nightly", ScheduledWork::Backup, Limit::All),
            today(),
            "",
        )
        .unwrap();
    let whole = std::path::absolute("relative-data").unwrap();
    match smoke.task(&schedule).unwrap().definition {
        TaskDefinition::TaskXml(xml) => {
            let arguments = split_windows(&xml_unescape(xml_element(&xml, "Arguments")));
            let run = read_relay_token(&arguments[1]).unwrap();
            assert_eq!(run.data_folder, Some(whole));
        }
        TaskDefinition::Systemd { service, .. } => {
            assert!(service.contains(&whole.display().to_string()), "{service}");
        }
    }
}

#[test]
fn uninstalling_removes_the_tasks_of_another_data_folder_and_nothing_named_otherwise() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let mine = set(
        &scheduling,
        &place,
        new("Mine", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    // Set from another data folder: this one has no record of it.
    let elsewhere = Scheduling::new(
        place.folder.with_file_name("other-data"),
        systemd(None),
        memory.boxed(),
    );
    let theirs = elsewhere
        .set(
            WS,
            &place.workspace,
            new("Theirs", ScheduledWork::Backup, Limit::All),
            today(),
            "",
        )
        .unwrap();
    let mut expected = vec![mine.id.clone(), theirs.id.clone()];
    expected.sort();
    assert_eq!(scheduling.tasks_to_unregister(), expected);
    let mut removed = scheduling.unregister_all().unwrap();
    removed.sort();
    assert_eq!(removed, expected);
    assert!(memory.tasks().is_empty());

    // The real schedulers list only their own place, named exactly.
    let tasks = TaskScheduler::new("enodix", place.folder.join("scratch"));
    let listing = "\u{feff}\"\\enodix\\0123456789abcdef\",\"N/A\",\"Ready\"\r\n\
                   \"\\enodix\\0123456789ABCDEF\",\"N/A\",\"Ready\"\r\n\
                   \"\\enodix\\sub\\fedcba9876543210\",\"N/A\",\"Ready\"\r\n\
                   \"\\enodix-other\\1111111111111111\",\"N/A\",\"Ready\"\r\n\
                   \"\\Microsoft\\Windows\\2222222222222222\",\"N/A\",\"Ready\"\r\n\
                   \"\\enodix\\3333333333333333x\",\"N/A\",\"Ready\"\r\n\
                   \"\\ENODIX\\4444444444444444\",\"N/A\",\"Disabled\"\r\n\
                   INFO: something else\r\n";
    assert_eq!(
        tasks.ids_in_listing(listing),
        ["0123456789abcdef", "4444444444444444"]
    );
    let units = place.folder.join("units");
    std::fs::create_dir_all(&units).unwrap();
    for name in [
        "enodix-schedule-0123456789abcdef.timer",
        "enodix-schedule-0123456789abcdef.service",
        "enodix-schedule-fedcba9876543210.service",
        "enodix-schedule-ABCDEF0123456789.timer",
        "other-schedule-1111111111111111.timer",
        "enodix-schedule-2222222222222222.timer.bak",
        "enodix-backup.timer",
        "enodix-schedule-3333333333333333x.timer",
    ] {
        std::fs::write(units.join(name), "").unwrap();
    }
    assert_eq!(
        SystemdUser::new("enodix", &units).ids_in_folder(),
        ["0123456789abcdef", "fedcba9876543210"]
    );
}

#[test]
fn run_it_here_is_refused_when_what_the_schedule_runs_is_not_in_the_copy_open_now() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let parent = place.workspace.parent().unwrap().to_path_buf();
    let old = copy_of(&parent, "old", WS);
    with_jobs(&old, &["Save configs"]);
    std::fs::create_dir_all(old.join("core")).unwrap();
    let set_in = |new: NewSchedule| {
        scheduling
            .set(WS, &old, new, today(), "2026-12-20T10:00:00+01:00")
            .unwrap()
    };
    let nightly = set_in(new("Nightly", job("Save configs"), Limit::All));
    let core = set_in(new(
        "Core",
        ScheduledWork::Backup,
        Limit::Folder("core".into()),
    ));

    // The workspace moved, then its job was renamed and its folder "core"
    // went, in the new place: the old folder's schedules still name them.
    let new_place = copy_of(&parent, "new", WS);
    std::fs::remove_dir_all(&old).unwrap();
    with_jobs(&new_place, &["Configs"]);
    assert!(scheduling
        .rename_job(WS, &new_place, "Save configs", "Configs")
        .unwrap()
        .is_empty());
    let kept = std::fs::read(place.folder.join(format!("{WS}.yaml"))).unwrap();
    let calls = memory.calls();
    for (schedule, missing) in [(&nightly, "Save configs"), (&core, "core")] {
        assert_eq!(
            schedule_folder(schedule, WS, &new_place),
            ScheduleFolder::Left
        );
        let refused = scheduling
            .move_here(WS, &schedule.id, &new_place)
            .unwrap_err();
        assert!(
            matches!(&refused, SchedulingError::NotHere { name, .. } if *name == schedule.name),
            "{refused:?}"
        );
        let said = refused.to_string();
        assert!(said.contains(missing), "{said}");
        assert!(said.contains("Remove it and set it again"), "{said}");
    }
    assert_eq!(
        std::fs::read(place.folder.join(format!("{WS}.yaml"))).unwrap(),
        kept,
        "nothing moved"
    );
    assert_eq!(memory.calls(), calls, "nothing registered");

    // Once the copy open now has them, each moves.
    with_jobs(&new_place, &["Configs", "Save configs"]);
    std::fs::create_dir_all(new_place.join("core")).unwrap();
    for schedule in [&nightly, &core] {
        assert_eq!(
            scheduling
                .move_here(WS, &schedule.id, &new_place)
                .unwrap()
                .workspace,
            new_place
        );
    }
}

/// An id no schedule here has: another user's task of the app's name.
const THEIRS: &str = "fedcba9876543210";

#[test]
fn a_task_of_another_user_is_never_listed_replaced_or_removed() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    let mine = set(
        &scheduling,
        &place,
        new("Mine", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    let mut task = scheduling.task(&mine).unwrap();
    task.id = THEIRS.into();
    memory.put_theirs(task.clone());
    // Even when this data folder's record names it (a data folder two
    // users share).
    let mut recorded = scheduling.store().registered().unwrap();
    recorded.push(THEIRS.into());
    scheduling.store().record_registered(&recorded).unwrap();

    assert_eq!(memory.listed().unwrap(), std::slice::from_ref(&mine.id));
    assert_eq!(
        scheduling.tasks_to_unregister(),
        std::slice::from_ref(&mine.id)
    );
    assert_eq!(
        scheduling.unregister_all().unwrap(),
        std::slice::from_ref(&mine.id)
    );
    assert!(memory.tasks().is_empty());
    assert_eq!(memory.theirs().get(THEIRS), Some(&task));
    assert!(!memory.calls().contains(&format!("-{THEIRS}")));
}

#[test]
fn a_task_is_the_users_only_when_its_principal_names_them() {
    let user = TaskUser {
        sid: "S-1-5-21-1000-2000-3000-1001".into(),
        account: Some(r"DESKTOP-1\Pat".into()),
    };
    let task = |principals: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<Task version=\"1.2\" \
             xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n  \
             <RegistrationInfo><Documentation>schedule-fingerprint 0123456789abcdef \
             &lt;UserId&gt;S-1-5-21-1000-2000-3000-1001&lt;/UserId&gt;</Documentation>\
             </RegistrationInfo>\r\n  {principals}\r\n  <Settings/>\r\n</Task>"
        )
    };
    let principal = |inside: &str| {
        format!(
            "<Principals>\r\n    <Principal id=\"Author\">\r\n      {inside}\r\n      \
             <LogonType>InteractiveToken</LogonType>\r\n    </Principal>\r\n  </Principals>"
        )
    };
    for (inside, theirs) in [
        ("<UserId>S-1-5-21-1000-2000-3000-1001</UserId>", true),
        ("<UserId>s-1-5-21-1000-2000-3000-1001</UserId>", true),
        ("<UserId> S-1-5-21-1000-2000-3000-1001 </UserId>", true),
        (r"<UserId>DESKTOP-1\Pat</UserId>", true),
        (r"<UserId>desktop-1\PAT</UserId>", true),
        ("<UserId>S-1-5-21-1000-2000-3000-1002</UserId>", false),
        ("<UserId>S-1-5-21-1000-2000-3000-10011</UserId>", false),
        (r"<UserId>DESKTOP-1\Sam</UserId>", false),
        (r"<UserId>OTHER\Pat</UserId>", false),
        // A bare name could be another account of that name.
        ("<UserId>Pat</UserId>", false),
        ("<UserId/>", false),
        ("<UserId></UserId>", false),
        ("<GroupId>S-1-5-32-545</GroupId>", false),
        (
            "<UserId>S-1-5-21-1000-2000-3000-1001</UserId><GroupId>S-1-5-32-545</GroupId>",
            false,
        ),
        ("", false),
    ] {
        assert_eq!(user.owns(&task(&principal(inside))), theirs, "{inside:?}");
    }
    // No principal, two lists of them, or two of which one is someone
    // else's.
    assert!(!user.owns(&task("")));
    assert!(!user.owns(&task("<Principals/>")));
    assert!(!user.owns(&task(&format!(
        "{}{}",
        principal("<UserId>S-1-5-21-1000-2000-3000-1001</UserId>"),
        principal("<UserId>S-1-5-21-1000-2000-3000-1001</UserId>")
    ))));
    assert!(!user.owns(&task(
        "<Principals><Principal id=\"Author\"><UserId>S-1-5-21-1000-2000-3000-1001</UserId>\
         </Principal><Principal id=\"Other\"><UserId>S-1-5-21-9</UserId></Principal></Principals>"
    )));
    assert!(!user.owns("not a task"));
    // An account written with XML's entities.
    let odd = TaskUser {
        sid: "S-1-5-21-1".into(),
        account: Some(r"LAB\o'neil&co".into()),
    };
    assert!(odd.owns(&task(&principal(
        r"<UserId>LAB\o&apos;neil&amp;co</UserId>"
    ))));
    // Without an account, the SID alone.
    let sid_only = TaskUser {
        sid: "S-1-5-21-1".into(),
        account: None,
    };
    assert!(sid_only.owns(&task(&principal("<UserId>S-1-5-21-1</UserId>"))));
    assert!(!sid_only.owns(&task(&principal(r"<UserId>LAB\x</UserId>"))));
    #[cfg(windows)]
    assert!(TaskUser::current().is_some(), "the user the tests run as");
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

/// A rename the system refuses half way leaves every task as it was, the
/// ones already registered under the new name too.
#[test]
fn a_rename_refused_half_way_registers_the_old_tasks_again() {
    let place = place();
    let memory = MemoryScheduler::new();
    let scheduling = Scheduling::new(&place.folder, systemd(None), memory.boxed());
    for name in ["First", "Second", "Third"] {
        set(&scheduling, &place, new(name, job("Save"), Limit::All)).unwrap();
    }
    let kept = scheduling.list(WS).unwrap();
    let tasks = memory.tasks();
    memory.refuse_registering_one(&kept[2].id, "Access is denied.");
    let refused = scheduling.rename_job(WS, &place.workspace, "Save", "Configs");
    assert_eq!(
        refused,
        Err(SchedulingError::Register {
            name: kept[2].name.clone(),
            reason: "Access is denied.".into()
        })
    );
    assert_eq!(scheduling.list(WS).unwrap(), kept);
    let left = memory.tasks();
    for (id, task) in &tasks {
        assert_eq!(left[id].definition, task.definition, "{id}");
    }
}

/// A program for a test: `body` as a shell script in `folder`.
#[cfg(unix)]
fn script(folder: &std::path::Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(folder).unwrap();
    let file = folder.join("program");
    std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    file
}

/// systemd refusing a timer leaves no unit files of a new schedule, and
/// those of a schedule it had as they were.
#[cfg(unix)]
#[test]
fn a_timer_systemd_refuses_leaves_the_unit_files_as_they_were() {
    let place = place();
    let units = place.folder.join("units");
    let refusing = place.folder.join("refusing");
    let program = script(
        &place.folder.join("bin"),
        &format!(
            "if [ -e '{}' ] && [ \"$2\" = enable ]; then echo 'no bus' >&2; exit 1; fi",
            refusing.display()
        ),
    );
    let system = SystemdUser::new("enodix", &units).with_program(program);
    let scheduling = Scheduling::new(&place.folder, systemd(None), Box::new(system.clone()));
    let files = || {
        let mut files: Vec<(String, String)> = std::fs::read_dir(&units)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().into_string().unwrap(),
                    std::fs::read_to_string(entry.path()).unwrap(),
                )
            })
            .collect();
        files.sort();
        files
    };
    let kept = set(
        &scheduling,
        &place,
        new("Kept", ScheduledWork::Backup, Limit::All),
    )
    .unwrap();
    let before = files();
    assert_eq!(before.len(), 2);

    std::fs::write(&refusing, "").unwrap();
    let refused = set(
        &scheduling,
        &place,
        new("New", ScheduledWork::Backup, Limit::All),
    );
    assert!(refused.unwrap_err().to_string().contains("no bus"));
    assert_eq!(files(), before, "a new schedule's");
    assert_eq!(system.ids_in_folder(), std::slice::from_ref(&kept.id));

    let mut changed = new("Kept", job("Save"), Limit::All);
    changed.id = Some(kept.id.clone());
    set(&scheduling, &place, changed).unwrap_err();
    assert_eq!(files(), before, "a changed schedule's");
}

/// A query Task Scheduler does not answer is no missing task: removing a
/// schedule then says so. One that is not there, in a folder that is or is
/// not, still counts as removed.
#[cfg(unix)]
#[test]
fn a_task_that_cannot_be_looked_at_is_not_taken_for_a_missing_one() {
    let place = place();
    let id = "0123456789abcdef";
    let scheduler = |name: &str, body: &str| {
        TaskScheduler::new("enodix", place.folder.join("scratch")).with_program(
            script(&place.folder.join(name), body),
            TaskUser {
                sid: "S-1-5-21-1".into(),
                account: None,
            },
        )
    };
    // The task is asked for with /XML, its folder with /TN, all without.
    let answers = |task: &str, folder: &str, all: &str| {
        format!("case \"$*\" in */XML*) {task};; */TN*) {folder};; *) {all};; esac")
    };
    let listed = r#"printf '%s\n' '"\enodix\0123456789abcdef","N/A","Ready"'"#;
    let others = r#"printf '%s\n' '"\Microsoft\Windows\Defrag","N/A","Ready"'"#;
    let fails = "echo 'ERROR: it does not answer' >&2; exit 1";

    let down = scheduler("down", &answers(fails, fails, fails));
    let error = down.unregister(id).unwrap_err();
    assert!(error.contains("it does not answer"), "{error}");
    assert!(down.fingerprint(id).is_err());
    assert!(down.listed().is_err());

    let there = scheduler("there", &answers(fails, listed, others));
    assert!(there
        .unregister(id)
        .unwrap_err()
        .contains("does not answer"));
    assert!(there.fingerprint(id).is_err());

    for (name, folder) in [("no-folder", fails), ("no-task", ":")] {
        let absent = scheduler(name, &answers(fails, folder, others));
        assert_eq!(absent.unregister(id), Ok(()), "{name}");
        assert_eq!(absent.fingerprint(id), Ok(None), "{name}");
        assert_eq!(absent.listed(), Ok(Vec::new()), "{name}");
    }
}

/// The real Task Scheduler takes the task's XML (awkward values and all),
/// shows back its fingerprint, lists it, and removes it; uninstalling
/// removes one this data folder has no record of, then the folder. It
/// registers a real task for this user, in a folder named
/// `enodix-test-<random>`, and removes the task and the folder again, so
/// it is ignored: run it by hand,
/// `cargo nextest run -p enodix-core --test schedule_registration
/// --run-ignored only task_scheduler`.
#[cfg(windows)]
#[test]
#[ignore = "registers a real task with Task Scheduler (and removes it)"]
fn task_scheduler_takes_the_task_and_removes_it() {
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
        assert_eq!(
            scheduler.fingerprint(&schedule.id).unwrap(),
            Some(task.fingerprint.clone())
        );
        assert!(scheduling.reconcile().is_empty());
        // Listed only as the current user's own: the principal Task
        // Scheduler recorded names them.
        assert_eq!(
            scheduler.listed().unwrap(),
            std::slice::from_ref(&schedule.id)
        );
        // The folder stays while it holds a task: tidying leaves it, and
        // Task Scheduler itself refuses to delete it.
        scheduler.tidy();
        let deleted = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!(
                    "$s = New-Object -ComObject Schedule.Service; $s.Connect(); \
                     try {{ $s.GetFolder('\\').DeleteFolder('{product}', 0); exit 0 }} \
                     catch {{ exit 3 }}"
                ),
            ])
            .status()
            .unwrap();
        assert_eq!(
            deleted.code(),
            Some(3),
            "a folder holding a task was deleted"
        );
        assert_eq!(
            scheduler.fingerprint(&schedule.id).unwrap(),
            Some(task.fingerprint.clone())
        );
        scheduling.remove(WS, &schedule.id).unwrap();
        assert_eq!(scheduler.fingerprint(&schedule.id).unwrap(), None);
        // Uninstalling: a task this data folder has no record of (set from
        // another one) goes too, and then the folder.
        set(
            &scheduling,
            &place,
            new("Other", ScheduledWork::Backup, Limit::All),
        )
        .unwrap();
        std::fs::remove_dir_all(&place.folder).unwrap();
        assert_eq!(scheduling.unregister_all().unwrap().len(), 1);
        assert!(scheduler.listed().unwrap().is_empty());
    }));
    let _ = scheduling.unregister_all();
    // Whether the folder is still there; removed if it is.
    let folder_left = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "$s = New-Object -ComObject Schedule.Service; $s.Connect(); \
                 $root = $s.GetFolder('\\'); \
                 try {{ $null = $root.GetFolder('{product}') }} catch {{ exit 0 }}; \
                 $root.DeleteFolder('{product}', 0); exit 1"
            ),
        ])
        .status()
        .map(|status| !status.success())
        .unwrap_or(false);
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
    assert!(!folder_left, "the task folder stayed after the last task");
}
