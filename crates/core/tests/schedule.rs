//! When a schedule runs (#329): its times of day, when it is next due, and
//! what the system's schedulers are given, so that Task Scheduler and a
//! systemd timer run it at the same moments; and the headless binary's
//! arguments for a scheduled run.

use std::path::PathBuf;

use chrono::{NaiveDate, NaiveDateTime};
use enodix_core::inventory::Limit;
use enodix_core::schedule::{
    Day, ScheduleError, ScheduleWhen, ScheduledRun, ScheduledWork, TimeOfDay,
};

fn at(text: &str) -> TimeOfDay {
    text.parse().unwrap()
}

fn moment(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
}

fn daily(time: &str) -> ScheduleWhen {
    ScheduleWhen::Daily { at: at(time) }
}

fn weekly(days: &[Day], time: &str) -> ScheduleWhen {
    ScheduleWhen::Weekly {
        days: days.to_vec(),
        at: at(time),
    }
}

fn every(hours: u8, from: &str) -> ScheduleWhen {
    ScheduleWhen::EveryHours {
        hours,
        from: at(from),
    }
}

#[test]
fn times_of_day_are_read_and_written_as_hh_mm() {
    assert_eq!(at("02:00").to_string(), "02:00");
    assert_eq!(at("7:05").to_string(), "07:05");
    assert_eq!(at("23:59"), TimeOfDay::new(23, 59).unwrap());
    for bad in [
        "24:00", "12:60", "12", "12:5", "1:2:3", "-1:00", "ab:cd", "",
    ] {
        assert_eq!(
            bad.parse::<TimeOfDay>(),
            Err(ScheduleError::BadTime(bad.to_string())),
            "{bad}"
        );
    }
    // In files: a string, and the kinds by name.
    let json = serde_json::to_value(weekly(&[Day::Fri, Day::Mon], "02:30")).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"kind": "weekly", "days": ["fri", "mon"], "at": "02:30"})
    );
    let read: ScheduleWhen = serde_json::from_value(
        serde_json::json!({"kind": "everyHours", "hours": 6, "from": "1:00"}),
    )
    .unwrap();
    assert_eq!(read, every(6, "01:00"));
    assert!(serde_json::from_value::<ScheduleWhen>(
        serde_json::json!({"kind": "daily", "at": "25:00"})
    )
    .is_err());
}

#[test]
fn what_cannot_be_a_schedule_is_refused() {
    assert_eq!(weekly(&[], "02:00").check(), Err(ScheduleError::NoDays));
    assert_eq!(
        weekly(&[Day::Mon, Day::Tue, Day::Mon], "02:00").check(),
        Err(ScheduleError::DayTwice("Monday"))
    );
    assert_eq!(every(0, "00:00").check(), Err(ScheduleError::Hours(0)));
    assert_eq!(every(24, "00:00").check(), Err(ScheduleError::Hours(24)));
    assert!(every(23, "00:00").check().is_ok());
    assert_eq!(
        every(0, "00:00").next_after(moment("2026-12-20 10:00")),
        None
    );
}

#[test]
fn every_n_hours_restarts_each_day_from_its_first_time() {
    let times = |when: ScheduleWhen| -> Vec<String> {
        when.times().iter().map(ToString::to_string).collect()
    };
    assert_eq!(
        times(every(6, "01:00")),
        ["01:00", "07:00", "13:00", "19:00"]
    );
    // 5 does not divide 24: four hours between the last and the first.
    assert_eq!(
        times(every(5, "22:30")),
        ["03:30", "08:30", "13:30", "18:30", "22:30"]
    );
    assert_eq!(times(every(1, "00:15")).len(), 24);
    assert_eq!(times(every(23, "12:00")), ["11:00", "12:00"]);
    assert_eq!(times(daily("02:00")), ["02:00"]);
}

/// 2026-12-20 is a Sunday.
#[test]
fn the_next_due_time_is_the_first_after_now() {
    let now = moment("2026-12-20 10:00");
    assert_eq!(
        daily("02:00").next_after(now),
        Some(moment("2026-12-21 02:00"))
    );
    assert_eq!(
        daily("10:00").next_after(now),
        Some(moment("2026-12-21 10:00")),
        "strictly after"
    );
    assert_eq!(
        daily("10:01").next_after(now),
        Some(moment("2026-12-20 10:01"))
    );
    assert_eq!(
        every(6, "01:00").next_after(now),
        Some(moment("2026-12-20 13:00"))
    );
    assert_eq!(
        every(6, "01:00").next_after(moment("2026-12-20 23:00")),
        Some(moment("2026-12-21 01:00"))
    );
    assert_eq!(
        weekly(&[Day::Wed, Day::Mon], "02:00").next_after(now),
        Some(moment("2026-12-21 02:00"))
    );
    assert_eq!(
        weekly(&[Day::Sun], "09:00").next_after(now),
        Some(moment("2026-12-27 09:00")),
        "a week on, the day itself having passed"
    );
    assert_eq!(
        weekly(&[Day::Sun], "11:00").next_after(now),
        Some(moment("2026-12-20 11:00"))
    );
    // Across the end of a year; a week on from the very moment.
    assert_eq!(
        daily("00:30").next_after(moment("2026-12-31 23:00")),
        Some(moment("2027-01-01 00:30"))
    );
    assert_eq!(
        weekly(&[Day::Fri], "23:59").next_after(moment("2027-01-01 23:59")),
        Some(moment("2027-01-08 23:59"))
    );
}

#[test]
fn people_read_a_schedule_in_words() {
    assert_eq!(daily("02:00").to_string(), "every day at 02:00");
    assert_eq!(
        weekly(&[Day::Fri, Day::Mon, Day::Wed], "02:00").to_string(),
        "on Monday, Wednesday and Friday at 02:00"
    );
    assert_eq!(
        weekly(&[Day::Sat], "06:30").to_string(),
        "on Saturday at 06:30"
    );
    assert_eq!(every(1, "00:00").to_string(), "every hour from 00:00");
    assert_eq!(every(6, "01:00").to_string(), "every 6 hours from 01:00");
}

/// A systemd timer and Task Scheduler are given the same moments.
#[test]
fn both_schedulers_get_the_same_times() {
    assert_eq!(daily("02:00").on_calendar(), "*-*-* 02:00:00");
    assert_eq!(
        weekly(&[Day::Sun, Day::Mon], "02:05").on_calendar(),
        "Mon,Sun *-*-* 02:05:00"
    );
    assert_eq!(
        every(5, "22:30").on_calendar(),
        "*-*-* 03,08,13,18,22:30:00"
    );

    let start = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
    assert_eq!(
        daily("02:00").task_triggers(start),
        "<Triggers><CalendarTrigger><StartBoundary>2026-12-20T02:00:00</StartBoundary>\
         <Enabled>true</Enabled><ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>\
         </CalendarTrigger></Triggers>"
    );
    let weekly = weekly(&[Day::Fri, Day::Mon], "02:00").task_triggers(start);
    assert!(
        weekly.contains(
            "<ScheduleByWeek><WeeksInterval>1</WeeksInterval><DaysOfWeek><Monday/><Friday/>\
             </DaysOfWeek></ScheduleByWeek>"
        ),
        "{weekly}"
    );
    let hourly = every(5, "22:30").task_triggers(start);
    assert_eq!(hourly.matches("<CalendarTrigger>").count(), 5, "{hourly}");
    for time in ["03:30", "08:30", "13:30", "18:30", "22:30"] {
        assert!(
            hourly.contains(&format!(
                "<StartBoundary>2026-12-20T{time}:00</StartBoundary>"
            )),
            "{time}: {hourly}"
        );
    }
}

fn scheduled(work: ScheduledWork, limit: Limit) -> ScheduledRun {
    ScheduledRun {
        name: "Nightly".into(),
        work,
        workspace: PathBuf::from("/work/-inventory"),
        limit,
        digest: "ab".repeat(32),
        production: false,
        guarded: false,
        allow_skipped: false,
    }
}

#[test]
fn a_scheduled_run_s_arguments_pin_the_plan_and_end_the_options() {
    let digest = "ab".repeat(32);
    assert_eq!(
        scheduled(ScheduledWork::Backup, Limit::All).arguments(),
        [
            "backup".to_string(),
            "--scheduled=Nightly".into(),
            format!("--expect-digest={digest}"),
            "--".into(),
            "/work/-inventory".into(),
        ]
    );
    let mut run = scheduled(
        ScheduledWork::SavedJob {
            name: "-Reset BGP".into(),
        },
        Limit::Hosts(vec!["Site/r1.yaml".into(), "-odd.yaml".into()]),
    );
    run.production = true;
    run.guarded = true;
    run.allow_skipped = true;
    assert_eq!(
        run.arguments(),
        [
            "run".to_string(),
            "--scheduled=Nightly".into(),
            format!("--expect-digest={digest}"),
            "--production".into(),
            "--confirm-guarded".into(),
            "--allow-skipped".into(),
            "--host=Site/r1.yaml".into(),
            "--host=-odd.yaml".into(),
            "--".into(),
            "/work/-inventory".into(),
            "-Reset BGP".into(),
        ]
    );
    let folder = scheduled(ScheduledWork::Backup, Limit::Folder("Europe/Paris".into()));
    assert!(folder
        .arguments()
        .contains(&"--folder=Europe/Paris".to_string()));
    let root = scheduled(ScheduledWork::Backup, Limit::Folder("/".into()));
    assert!(!root.arguments().iter().any(|a| a.starts_with("--folder")));
    let filter = scheduled(ScheduledWork::Backup, Limit::Filter("Core".into()));
    assert!(filter.arguments().contains(&"--filter=Core".to_string()));
}
