//! When a saved job or a config backup runs by itself (#329), and the
//! command line that runs it.
//!
//! Decided for #329: the app registers a schedule with the system's own
//! scheduler (Task Scheduler on Windows, a systemd user timer on Linux),
//! which runs `enodix-cli run` or `backup` with `--scheduled` and the
//! digest of the plan the user reviewed. This module holds what does not
//! depend on where a schedule is kept or how it is registered:
//!
//! - [`ScheduleWhen`]: every day at a time, on some days of the week at a
//!   time, or every N hours from a time of day. Each is a set of times of
//!   day ([`ScheduleWhen::times`]) on every day or on the days chosen, in
//!   local time, so that both schedulers run it at the same moments: a
//!   systemd `OnCalendar=` expression ([`ScheduleWhen::on_calendar`]) and
//!   one Task Scheduler calendar trigger per time of day
//!   ([`ScheduleWhen::task_triggers`]). "Every N hours" restarts each day
//!   at its first time: every 5 hours from 22:30 runs at 03:30, 08:30,
//!   13:30, 18:30 and 22:30, 4 hours apart around 22:30; an N that divides
//!   24 is every N hours exactly.
//! - [`ScheduleWhen::next_after`]: when it is next due after a moment.
//! - [`DueTimes`]: the same times as the headless binary is given them
//!   (`--due`), for a run that starts long after its time not to run
//!   ([`DueTimes::too_late`], #543).
//! - [`ScheduledRun::arguments`]: the headless binary's arguments for one
//!   scheduled run (never a login: the digest pins the plan, the binary
//!   reads the logins itself).

use std::fmt;
use std::path::PathBuf;

use chrono::{
    DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone,
};
use serde::{Deserialize, Serialize};

use crate::credentials::Profiles;
use crate::inventory::Limit;
use crate::job::{self, JobPlan, JobStep, JobTarget, Unattended};
use crate::workspace::Workspace;

mod due;
mod relay;
mod scheduling;
mod stored;
mod system;
mod task;

pub use due::{DueTimes, LATEST_START_MINUTES};
pub use relay::relay;
pub use scheduling::{
    schedule_folder, scheduling_for, NewSchedule, ReconcileFailure, Reconciled, ScheduleFolder,
    ScheduleNote, Scheduling, SchedulingError, SchedulingPlace, MAC_REFUSED, PORTABLE_REFUSED,
    SCHEDULES_FOLDER,
};
pub use stored::{is_schedule_id, Schedule, ScheduleStore, StoreError, REGISTERED_FILE};
pub use system::{FolderScheduler, SystemScheduler, SystemdUser, TaskScheduler, TaskUser};
pub use task::{
    fingerprint_in, read_relay_token, relay_token, systemd_environment, systemd_word, task_folder,
    unit_name, unit_prefix, windows_argument, xml_text, RelayRefused, RelayedRun, Runner,
    RunnerSettings, SystemTask, TaskDefinition, TaskProblem, FINGERPRINT_MARK, MOST_TOKEN_BYTES,
    RELAY_ARGUMENT,
};

/// The most hours "every N hours" takes: a day less one.
pub const MOST_HOURS: u8 = 23;

/// The longest name a schedule takes, in characters (the headless binary's
/// `--scheduled`).
pub const MOST_NAME_CHARACTERS: usize = 100;

/// A schedule's name as the headless binary takes it (`--scheduled`) and
/// keeps it in the runs it starts: `text` without the blanks at its ends,
/// 1 to [`MOST_NAME_CHARACTERS`] characters, none of them a control
/// character (a name is shown on one line, in a terminal too).
pub fn schedule_name(text: &str) -> Result<&str, ScheduleError> {
    let name = text.trim();
    if name.is_empty()
        || name.chars().count() > MOST_NAME_CHARACTERS
        || name.chars().any(char::is_control)
    {
        return Err(ScheduleError::BadName);
    }
    Ok(name)
}

/// A time of day, to the minute, in local time; `"HH:MM"` in files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeOfDay {
    hour: u8,
    minute: u8,
}

impl TimeOfDay {
    /// `hour` (0 to 23) and `minute` (0 to 59); `None` past them.
    pub fn new(hour: u8, minute: u8) -> Option<Self> {
        (hour < 24 && minute < 60).then_some(Self { hour, minute })
    }

    pub fn hour(self) -> u8 {
        self.hour
    }

    pub fn minute(self) -> u8 {
        self.minute
    }

    fn minutes(self) -> u32 {
        u32::from(self.hour) * 60 + u32::from(self.minute)
    }

    fn from_minutes(minutes: u32) -> Self {
        let minutes = minutes % (24 * 60);
        Self {
            hour: (minutes / 60) as u8,
            minute: (minutes % 60) as u8,
        }
    }

    fn naive(self) -> NaiveTime {
        NaiveTime::from_hms_opt(self.hour.into(), self.minute.into(), 0)
            .expect("a time of day is valid")
    }
}

impl fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

impl std::str::FromStr for TimeOfDay {
    type Err = ScheduleError;

    /// `H:MM` or `HH:MM`, 24-hour.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bad = || ScheduleError::BadTime(text.to_string());
        let (hour, minute) = text.trim().split_once(':').ok_or_else(bad)?;
        let digits = |part: &str, lengths: std::ops::RangeInclusive<usize>| {
            (lengths.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse::<u8>().ok())
                .flatten()
        };
        match (digits(hour, 1..=2), digits(minute, 2..=2)) {
            (Some(hour), Some(minute)) => Self::new(hour, minute).ok_or_else(bad),
            _ => Err(bad()),
        }
    }
}

impl Serialize for TimeOfDay {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for TimeOfDay {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// A day of the week; `mon` ... `sun` in files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Day {
    /// Monday first.
    pub const ALL: [Day; 7] = [
        Day::Mon,
        Day::Tue,
        Day::Wed,
        Day::Thu,
        Day::Fri,
        Day::Sat,
        Day::Sun,
    ];

    /// Its name, as people read it.
    pub fn name(self) -> &'static str {
        match self {
            Day::Mon => "Monday",
            Day::Tue => "Tuesday",
            Day::Wed => "Wednesday",
            Day::Thu => "Thursday",
            Day::Fri => "Friday",
            Day::Sat => "Saturday",
            Day::Sun => "Sunday",
        }
    }

    /// systemd's abbreviation.
    fn systemd(self) -> &'static str {
        &self.name()[..3]
    }
}

/// When a schedule runs, in local time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScheduleWhen {
    /// Every day at `at`.
    Daily { at: TimeOfDay },
    /// On each of `days` at `at`.
    Weekly { days: Vec<Day>, at: TimeOfDay },
    /// Every `hours` hours from `from`, each day again from `from` (see the
    /// module).
    EveryHours { hours: u8, from: TimeOfDay },
}

/// Why a schedule cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScheduleError {
    #[error("{0:?} is not a time of day (HH:MM, 24-hour)")]
    BadTime(String),
    #[error("a weekly schedule needs at least one day")]
    NoDays,
    #[error("{0} is given twice")]
    DayTwice(&'static str),
    #[error("every {0} hours: give 1 to {MOST_HOURS} hours")]
    Hours(u8),
    #[error(
        "a schedule's name is 1 to {MOST_NAME_CHARACTERS} characters, none of them a control \
         character"
    )]
    BadName,
    #[error("a schedule's name has no blanks at its ends (the runs it starts would name it without them)")]
    NameBlanks,
    #[error("a schedule's id is 16 lower-case hex digits")]
    BadId,
    #[error("a schedule needs the digest of the plan that was reviewed")]
    BadDigest,
    #[error("a schedule's saved job needs a name")]
    BadJob,
    #[error(
        "{0:?} is not when a schedule is due: one or more times (HH:MM, 24-hour) with commas \
         between them, after the days if it is not every day (Mon,Fri 02:00)"
    )]
    BadDue(String),
}

impl ScheduleWhen {
    /// Whether it can be used: a weekly schedule has days, each once; every
    /// N hours has 1 to [`MOST_HOURS`].
    pub fn check(&self) -> Result<(), ScheduleError> {
        match self {
            Self::Daily { .. } => Ok(()),
            Self::Weekly { days, .. } => {
                if days.is_empty() {
                    return Err(ScheduleError::NoDays);
                }
                for (index, day) in days.iter().enumerate() {
                    if days[..index].contains(day) {
                        return Err(ScheduleError::DayTwice(day.name()));
                    }
                }
                Ok(())
            }
            Self::EveryHours { hours, .. } => {
                if (1..=MOST_HOURS).contains(hours) {
                    Ok(())
                } else {
                    Err(ScheduleError::Hours(*hours))
                }
            }
        }
    }

    /// The times of day it runs, earliest first. For a schedule that does
    /// not pass [`Self::check`], "every N hours" counts N as 1 to
    /// [`MOST_HOURS`]: check it first.
    pub fn times(&self) -> Vec<TimeOfDay> {
        match self {
            Self::Daily { at } | Self::Weekly { at, .. } => vec![*at],
            Self::EveryHours { hours, from } => {
                let step = u32::from((*hours).clamp(1, MOST_HOURS)) * 60;
                let mut times: Vec<TimeOfDay> = (0..)
                    .map(|n| n * step)
                    .take_while(|offset| *offset < 24 * 60)
                    .map(|offset| TimeOfDay::from_minutes(from.minutes() + offset))
                    .collect();
                times.sort_unstable();
                times
            }
        }
    }

    /// The days it runs on, Monday first: every day but for a weekly
    /// schedule.
    pub fn days(&self) -> Vec<Day> {
        match self {
            Self::Weekly { days, .. } => Day::ALL
                .into_iter()
                .filter(|day| days.contains(day))
                .collect(),
            _ => Day::ALL.to_vec(),
        }
    }

    /// When it is next due after `after` (strictly), as a time on the
    /// local clock, or `None` for a schedule that does not pass
    /// [`Self::check`].
    ///
    /// It knows nothing of time zones: on the days the clock moves for
    /// summer time, the time it gives may not exist (skipped when the
    /// clock moves forward) or exist twice (when it moves back). A caller
    /// turning it into a moment (`Local.from_local_datetime(&due)`) must
    /// take all three answers, never `single().unwrap()`:
    ///
    /// - `Single`: that moment;
    /// - `Ambiguous(earlier, later)`: the earlier (the schedule is due
    ///   once, not twice);
    /// - `None` (skipped): no such moment that day. Say the time as
    ///   written ("02:30, skipped by the clock change") or the first
    ///   moment after the gap; how Task Scheduler and a systemd timer
    ///   treat such a time is each their own and has not been checked
    ///   here.
    pub fn next_after(&self, after: NaiveDateTime) -> Option<NaiveDateTime> {
        self.check().ok()?;
        let days = self.days();
        let times = self.times();
        // A weekly schedule is due within a week and a day.
        (0..=8).find_map(|ahead| {
            let date = after.date() + Duration::days(ahead);
            let day = Day::ALL[date.weekday().num_days_from_monday() as usize];
            if !days.contains(&day) {
                return None;
            }
            times
                .iter()
                .map(|time| date.and_time(time.naive()))
                .find(|due| *due > after)
        })
    }

    /// systemd's `OnCalendar=` for it (local time); refused for a
    /// schedule that does not pass [`Self::check`] (a weekly one with no
    /// days would run every day).
    pub fn on_calendar(&self) -> Result<String, ScheduleError> {
        self.check()?;
        let times = self.times();
        let minute = times.first().map_or(0, |time| time.minute);
        let hours: Vec<String> = times
            .iter()
            .map(|time| format!("{:02}", time.hour))
            .collect();
        let days = match self {
            Self::Weekly { .. } => {
                let days: Vec<&str> = self.days().into_iter().map(Day::systemd).collect();
                format!("{} ", days.join(","))
            }
            _ => String::new(),
        };
        Ok(format!("{days}*-*-* {}:{minute:02}:00", hours.join(",")))
    }

    /// Task Scheduler's triggers for it, as the `<Triggers>` element of a
    /// task's XML: one calendar trigger per time of day, from `start` (the
    /// day it is set), in local time. Refused for a schedule that does not
    /// pass [`Self::check`] (Task Scheduler refuses a week with no days).
    pub fn task_triggers(&self, start: NaiveDate) -> Result<String, ScheduleError> {
        self.check()?;
        let schedule = match self {
            Self::Weekly { .. } => {
                let days: String = self
                    .days()
                    .into_iter()
                    .map(|day| format!("<{}/>", day.name()))
                    .collect();
                format!(
                    "<ScheduleByWeek><WeeksInterval>1</WeeksInterval><DaysOfWeek>{days}</DaysOfWeek></ScheduleByWeek>"
                )
            }
            _ => "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>".to_string(),
        };
        let triggers: String = self
            .times()
            .into_iter()
            .map(|time| {
                format!(
                    "<CalendarTrigger><StartBoundary>{}</StartBoundary><Enabled>true</Enabled>{schedule}</CalendarTrigger>",
                    start.and_time(time.naive()).format("%Y-%m-%dT%H:%M:%S")
                )
            })
            .collect();
        Ok(format!("<Triggers>{triggers}</Triggers>"))
    }
}

impl fmt::Display for ScheduleWhen {
    /// As people read it: "every day at 02:00", "on Monday and Friday at
    /// 02:00", "every 6 hours from 01:00".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Daily { at } => write!(f, "every day at {at}"),
            Self::Weekly { at, .. } => {
                let names: Vec<&str> = self.days().into_iter().map(Day::name).collect();
                let days = match names.as_slice() {
                    [] => String::new(),
                    [one] => (*one).to_string(),
                    [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
                };
                write!(f, "on {days} at {at}")
            }
            Self::EveryHours { hours: 1, from } => write!(f, "every hour from {from}"),
            Self::EveryHours { hours, from } => write!(f, "every {hours} hours from {from}"),
        }
    }
}

/// What a schedule runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScheduledWork {
    /// The config backup of the hosts in the limit.
    Backup,
    /// The saved job `name`, within the limit.
    SavedJob { name: String },
}

/// One scheduled run of the headless binary, as the system's scheduler
/// starts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledRun {
    /// The schedule's name: the kept run names it (`--scheduled`). See
    /// [`schedule_name`]; with no blanks at its ends, as the binary would
    /// drop them.
    pub name: String,
    pub work: ScheduledWork,
    /// The workspace's folder.
    pub workspace: PathBuf,
    pub limit: Limit,
    /// The review digest of the plan the user reviewed (`--plan`): the run
    /// refuses any other.
    pub digest: String,
    /// The user's yes, given when the schedule was set, to production
    /// hosts and to the lines the command guard asks about.
    pub production: bool,
    pub guarded: bool,
    /// Hosts left out (skipped) do not fail the run.
    pub allow_skipped: bool,
}

impl ScheduledRun {
    /// Whether the binary takes its name as it is: [`schedule_name`], and
    /// no blanks at its ends (the binary drops them, so its runs would
    /// name another schedule).
    pub fn check(&self) -> Result<(), ScheduleError> {
        if schedule_name(&self.name)? != self.name {
            return Err(ScheduleError::NameBlanks);
        }
        Ok(())
    }

    /// The headless binary's arguments (after the program): the command,
    /// the switches and the limit (each `--option=value`, so that no value
    /// is taken for an option), then `--` and the workspace and the saved
    /// job, which may start with a dash. No login is ever among them.
    /// Refused when the name does not pass [`Self::check`].
    pub fn arguments(&self) -> Result<Vec<String>, ScheduleError> {
        self.check()?;
        let mut arguments = vec![match self.work {
            ScheduledWork::Backup => "backup".to_string(),
            ScheduledWork::SavedJob { .. } => "run".to_string(),
        }];
        arguments.push(format!("--scheduled={}", self.name));
        arguments.push(format!("--expect-digest={}", self.digest));
        for (given, switch) in [
            (self.production, "--production"),
            (self.guarded, "--confirm-guarded"),
            (self.allow_skipped, "--allow-skipped"),
        ] {
            if given {
                arguments.push(switch.to_string());
            }
        }
        match &self.limit {
            Limit::All => {}
            // The root folder is everything.
            Limit::Folder(path) if path.trim_matches(['/', '\\']).is_empty() => {}
            Limit::Folder(path) => arguments.push(format!("--folder={path}")),
            Limit::Filter(name) => arguments.push(format!("--filter={name}")),
            Limit::Hosts(ids) => arguments.extend(ids.iter().map(|id| format!("--host={id}"))),
        }
        arguments.push("--".to_string());
        arguments.push(self.workspace.display().to_string());
        if let ScheduledWork::SavedJob { name } = &self.work {
            arguments.push(name.clone());
        }
        Ok(arguments)
    }
}

/// When a schedule is next due, as the user is shown it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextDue {
    /// The moment, RFC 3339; `None` when the clock skips that time.
    pub at: Option<String>,
    /// The time on the clock, `YYYY-MM-DD HH:MM`, as it was set.
    pub clock: String,
    /// The clock moves forward over that time (summer time): there is no
    /// such moment that day, and when it runs is the system scheduler's
    /// choice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

/// When `when` is next due after `now`, in `now`'s time zone. A time the
/// clock shows twice (summer time ends) is the earlier; one it skips
/// (summer time starts) is given as set, marked `skipped`.
pub fn next_due<Tz: TimeZone>(when: &ScheduleWhen, now: &DateTime<Tz>) -> Option<NextDue>
where
    Tz::Offset: fmt::Display,
{
    let due = when.next_after(now.naive_local())?;
    let clock = due.format("%Y-%m-%d %H:%M").to_string();
    let at = match now.timezone().from_local_datetime(&due) {
        LocalResult::Single(moment) => Some(moment),
        LocalResult::Ambiguous(earlier, _) => Some(earlier),
        LocalResult::None => None,
    };
    Some(NextDue {
        skipped: at.is_none(),
        at: at.map(|moment| moment.to_rfc3339()),
        clock,
    })
}

/// [`next_due`] on this computer's clock, from now.
pub fn next_due_here(when: &ScheduleWhen) -> Option<NextDue> {
    next_due(when, &chrono::Local::now())
}

/// Plans what a schedule runs as its scheduled run will (the headless
/// binary's `run` or `backup` with the same switches), for the user to
/// review: the target, and the plan whose
/// [`JobPlan::review_digest`] the schedule is set with. A saved job that
/// runs a Python script is refused, as the binary refuses it.
pub fn plan(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    work: &ScheduledWork,
    limit: &Limit,
    allowed: &Unattended,
) -> Result<(JobTarget, JobPlan), String> {
    let (target, plan) = match work {
        ScheduledWork::SavedJob { name } => {
            job::plan_saved_within(workspace, profiles, name, limit, allowed)
                .map_err(|error| error.to_string())?
        }
        ScheduledWork::Backup => {
            let target = job::target_of(workspace, limit).map_err(|error| error.to_string())?;
            let plan = job::plan_unattended(
                workspace,
                profiles,
                &target,
                &JobStep::ConfigBackup,
                None,
                allowed,
            )
            .map_err(|error| error.to_string())?;
            (target, plan)
        }
    };
    if plan.step.runs_script() {
        return Err("the saved job runs a Python script, which a schedule cannot run".into());
    }
    Ok((target, plan))
}
