//! When a schedule runs (#329): its times of day, when it is next due, and
//! what the system's schedulers are given, so that Task Scheduler and a
//! systemd timer run it at the same moments; and the headless binary's
//! arguments for a scheduled run.

use std::path::PathBuf;

use chrono::{DateTime, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone, Utc};
use enodix_core::inventory::Limit;
use enodix_core::schedule::{
    schedule_name, Day, DueTimes, ScheduleError, ScheduleWhen, ScheduledRun, ScheduledWork,
    TimeOfDay,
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

/// A schedule that cannot be used gives neither scheduler anything: a week
/// with no days would be every day for systemd and is refused by Task
/// Scheduler, and an hour count out of range is not quietly taken as
/// another.
#[test]
fn neither_scheduler_is_given_a_schedule_that_cannot_be_used() {
    let start = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
    for (when, error) in [
        (weekly(&[], "02:00"), ScheduleError::NoDays),
        (
            weekly(&[Day::Fri, Day::Fri], "02:00"),
            ScheduleError::DayTwice("Friday"),
        ),
        (every(0, "01:00"), ScheduleError::Hours(0)),
        (every(24, "01:00"), ScheduleError::Hours(24)),
        (every(200, "01:00"), ScheduleError::Hours(200)),
    ] {
        assert_eq!(when.on_calendar(), Err(error.clone()), "{when:?}");
        assert_eq!(when.task_triggers(start), Err(error), "{when:?}");
    }
    assert_eq!(
        every(23, "01:00").on_calendar().unwrap(),
        "*-*-* 00,01:00:00"
    );
}

/// A schedule's name follows the headless binary's rule for `--scheduled`:
/// 1 to 100 characters once the blanks at its ends are dropped, no control
/// character; a scheduled run's arguments are refused for any other.
#[test]
fn a_schedule_s_name_is_one_the_binary_takes() {
    assert_eq!(schedule_name("  Nightly \t"), Ok("Nightly"));
    assert_eq!(
        schedule_name(&"é".repeat(100)),
        Ok("é".repeat(100).as_str())
    );
    for bad in [
        String::new(),
        "   ".into(),
        "x".repeat(101),
        "Night\nly".into(),
        "Night\u{1b}[31mly".into(),
        "Nightly\u{7f}".into(),
    ] {
        assert_eq!(schedule_name(&bad), Err(ScheduleError::BadName), "{bad:?}");
    }

    let mut run = scheduled(ScheduledWork::Backup, Limit::All);
    run.name = "x".repeat(101);
    assert_eq!(run.arguments(), Err(ScheduleError::BadName));
    run.name = "Night\rly".into();
    assert_eq!(run.check(), Err(ScheduleError::BadName));
    run.name = " Nightly".into();
    assert_eq!(run.arguments(), Err(ScheduleError::NameBlanks));
    run.name = "x".repeat(100);
    assert!(run.arguments().is_ok());
}

/// The next due time is a time on the local clock: on the night the clock
/// moves forward it may be a time that does not exist, and on the night it
/// moves back one that exists twice. It is given as written either way;
/// turning it into a moment is the caller's (see `next_after`).
#[test]
fn the_next_due_time_is_a_time_on_the_clock_whatever_the_clock_does() {
    // 02:30 on 2027-03-28 is skipped in most of Europe (02:00 -> 03:00)
    // and 02:30 on 2027-10-31 happens twice (03:00 -> 02:00).
    assert_eq!(
        daily("02:30").next_after(moment("2027-03-28 01:59")),
        Some(moment("2027-03-28 02:30"))
    );
    assert_eq!(
        daily("02:30").next_after(moment("2027-10-31 02:30")),
        Some(moment("2027-11-01 02:30"))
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
    assert_eq!(daily("02:00").on_calendar().unwrap(), "*-*-* 02:00:00");
    assert_eq!(
        weekly(&[Day::Sun, Day::Mon], "02:05")
            .on_calendar()
            .unwrap(),
        "Mon,Sun *-*-* 02:05:00"
    );
    assert_eq!(
        every(5, "22:30").on_calendar().unwrap(),
        "*-*-* 03,08,13,18,22:30:00"
    );

    let start = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
    assert_eq!(
        daily("02:00").task_triggers(start).unwrap(),
        "<Triggers><CalendarTrigger><StartBoundary>2026-12-20T02:00:00</StartBoundary>\
         <Enabled>true</Enabled><ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>\
         </CalendarTrigger></Triggers>"
    );
    let weekly = weekly(&[Day::Fri, Day::Mon], "02:00")
        .task_triggers(start)
        .unwrap();
    assert!(
        weekly.contains(
            "<ScheduleByWeek><WeeksInterval>1</WeeksInterval><DaysOfWeek><Monday/><Friday/>\
             </DaysOfWeek></ScheduleByWeek>"
        ),
        "{weekly}"
    );
    let hourly = every(5, "22:30").task_triggers(start).unwrap();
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
        scheduled(ScheduledWork::Backup, Limit::All)
            .arguments()
            .unwrap(),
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
        run.arguments().unwrap(),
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
        .unwrap()
        .contains(&"--folder=Europe/Paris".to_string()));
    let root = scheduled(ScheduledWork::Backup, Limit::Folder("/".into()));
    assert!(!root
        .arguments()
        .unwrap()
        .iter()
        .any(|a| a.starts_with("--folder")));
    let filter = scheduled(ScheduledWork::Backup, Limit::Filter("Core".into()));
    assert!(filter
        .arguments()
        .unwrap()
        .contains(&"--filter=Core".to_string()));
}

/// Whether a run of `when` that starts at `now` (on a clock that never
/// moves) is too late, and what it says.
fn too_late(when: &ScheduleWhen, now: &str) -> Option<String> {
    let clock = FixedOffset::east_opt(3600).unwrap();
    let now = clock.from_local_datetime(&moment(now)).unwrap();
    DueTimes::of(when).unwrap().too_late(&now)
}

/// 2026-12-21 is a Monday. A timer started late (the computer slept) is for
/// the last time past, and that is over once it is ten minutes ago (#543).
#[test]
fn a_run_that_starts_long_after_its_time_is_too_late() {
    let night = daily("02:00");
    for in_time in ["2026-12-21 02:00", "2026-12-21 02:01", "2026-12-21 02:10"] {
        assert_eq!(too_late(&night, in_time), None, "{in_time}");
    }
    // The clock was set back a moment after the start; but just before the
    // time, a run is still the missed one of the night before.
    let just_before = |seconds: i64| {
        let clock = FixedOffset::east_opt(3600).unwrap();
        let due = clock
            .from_local_datetime(&moment("2026-12-21 02:00"))
            .unwrap();
        let now = due - chrono::Duration::seconds(seconds);
        DueTimes::of(&daily("02:00")).unwrap().too_late(&now)
    };
    assert_eq!(just_before(2), None);
    assert!(just_before(40).is_some());
    let reason = too_late(&night, "2026-12-21 08:30").unwrap();
    assert!(reason.contains("due at 2026-12-21 02:00"), "{reason}");
    assert!(reason.contains("start at 2026-12-21 08:30"), "{reason}");
    assert!(too_late(&night, "2026-12-21 02:11").is_some());
    // Yesterday's, before today's.
    let reason = too_late(&night, "2026-12-21 01:00").unwrap();
    assert!(reason.contains("due at 2026-12-20 02:00"), "{reason}");
    // Over midnight.
    assert_eq!(too_late(&daily("23:55"), "2026-12-22 00:03"), None);

    // The time of day alone does not do: on Tuesday, Monday's is a day ago,
    // and on Sunday, last Monday's is six.
    let mondays = weekly(&[Day::Mon], "02:00");
    assert_eq!(too_late(&mondays, "2026-12-21 02:05"), None);
    for late in ["2026-12-22 02:05", "2026-12-27 02:05", "2026-12-28 01:00"] {
        let reason = too_late(&mondays, late).unwrap();
        assert!(reason.contains("due at 2026-12-21 02:00"), "{reason}");
    }

    // Of a night's missed runs, the one it is nearly time for goes.
    let often = every(6, "01:00");
    assert_eq!(too_late(&often, "2026-12-21 07:05"), None);
    let reason = too_late(&often, "2026-12-21 08:30").unwrap();
    assert!(reason.contains("due at 2026-12-21 07:00"), "{reason}");
}

/// Central European time in 2026: an hour more from 29 March 01:00 UTC to
/// 25 October 01:00 UTC.
#[derive(Clone, Copy, Debug)]
struct Europe;

fn hours(hours: i32) -> FixedOffset {
    FixedOffset::east_opt(hours * 3600).unwrap()
}

impl TimeZone for Europe {
    type Offset = FixedOffset;

    fn from_offset(_: &FixedOffset) -> Self {
        Self
    }

    fn offset_from_local_date(&self, _: &NaiveDate) -> LocalResult<FixedOffset> {
        unimplemented!("not asked for")
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
        let is = |offset: i32| {
            let utc = *local - hours(offset).fix();
            self.offset_from_utc_datetime(&utc) == hours(offset)
        };
        match (is(2), is(1)) {
            (true, true) => LocalResult::Ambiguous(hours(2), hours(1)),
            (true, false) => LocalResult::Single(hours(2)),
            (false, true) => LocalResult::Single(hours(1)),
            (false, false) => LocalResult::None,
        }
    }

    fn offset_from_utc_date(&self, _: &NaiveDate) -> FixedOffset {
        unimplemented!("not asked for")
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
        let summer = moment("2026-03-29 01:00") <= *utc && *utc < moment("2026-10-25 01:00");
        hours(if summer { 2 } else { 1 })
    }
}

/// The nights the clock moves, a run started at any of the moments its time
/// could mean is in time.
#[test]
fn a_run_on_the_night_the_clock_moves_is_not_taken_for_late() {
    let at_utc = |text: &str| -> DateTime<Europe> {
        Utc.from_utc_datetime(&moment(text)).with_timezone(&Europe)
    };
    let half_past_two = DueTimes::of(&daily("02:30")).unwrap();

    // 29 March: 02:30 is skipped (01:59 is followed by 03:00, 01:00 UTC).
    for in_time in ["2026-03-29 01:01", "2026-03-29 01:31"] {
        assert_eq!(half_past_two.too_late(&at_utc(in_time)), None, "{in_time}");
    }
    assert!(half_past_two
        .too_late(&at_utc("2026-03-29 07:00"))
        .is_some_and(|reason| reason.contains("due at 2026-03-29 02:30")));

    // 25 October: 02:30 comes at 00:30 and at 01:30 UTC.
    for in_time in ["2026-10-25 00:31", "2026-10-25 01:31"] {
        assert_eq!(half_past_two.too_late(&at_utc(in_time)), None, "{in_time}");
    }
    assert!(half_past_two
        .too_late(&at_utc("2026-10-25 07:00"))
        .is_some());
    // An ordinary time that day, and the day after.
    let night = DueTimes::of(&daily("06:00")).unwrap();
    assert_eq!(night.too_late(&at_utc("2026-10-25 05:05")), None);
    assert_eq!(night.too_late(&at_utc("2026-10-26 05:05")), None);
    assert!(night.too_late(&at_utc("2026-10-26 04:05")).is_some());
}

/// What the unit gives the headless binary reads back as the same times.
#[test]
fn the_due_times_are_read_as_they_are_written() {
    for (when, text) in [
        (daily("02:00"), "02:00"),
        (every(6, "01:00"), "01:00,07:00,13:00,19:00"),
        (weekly(&[Day::Fri, Day::Mon], "02:30"), "Mon,Fri 02:30"),
    ] {
        let due = DueTimes::of(&when).unwrap();
        assert_eq!(due.to_string(), text);
        assert_eq!(text.parse::<DueTimes>().unwrap(), due);
    }
    assert!("mon 2:00".parse::<DueTimes>().is_ok());
    for bad in [
        "",
        "Mon",
        "Mon,",
        "02:00,",
        "25:00",
        "Mo 02:00",
        "Mon 02:00 x",
        "Mon, Fri 02:00",
    ] {
        assert_eq!(
            bad.parse::<DueTimes>(),
            Err(ScheduleError::BadDue(bad.to_string())),
            "{bad:?}"
        );
    }
    assert!(DueTimes::of(&weekly(&[], "02:00")).is_err());
}
