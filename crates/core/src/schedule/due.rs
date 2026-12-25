//! When a schedule's runs are due, as the headless binary is told
//! (`--due`), and whether one that starts now starts too late (#543).
//!
//! A systemd timer whose time passes while the computer sleeps starts its
//! service when the computer wakes up, however much later: a change planned
//! for 02:00 would go out at 08:30. systemd does not tell the service which
//! time it was started for, so the unit names all of them and the binary
//! finds the last one past. Task Scheduler leaves a missed time out by
//! itself (`StartWhenAvailable` is off), and its tasks name none: one can be
//! started by hand there at any time.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Datelike, Duration, LocalResult, TimeZone};

use super::{Day, ScheduleError, ScheduleWhen, TimeOfDay};

/// How long after its time a scheduled run may still start: a busy
/// computer's delay, not a night's sleep.
pub const LATEST_START_MINUTES: i64 = 10;

/// The times of day a schedule is due at, and the days: every day, or some
/// days of the week. As text `02:00`, `01:00,07:00,13:00,19:00` or
/// `Mon,Fri 02:00`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueTimes {
    days: Vec<Day>,
    times: Vec<TimeOfDay>,
}

impl DueTimes {
    /// Those of `when`; refused when it does not pass
    /// [`ScheduleWhen::check`].
    pub fn of(when: &ScheduleWhen) -> Result<Self, ScheduleError> {
        when.check()?;
        Ok(Self {
            days: when.days(),
            times: when.times(),
        })
    }

    /// Why a run that starts `now` is not to run, when the time it is for
    /// was more than [`LATEST_START_MINUTES`] ago: the reason its kept run
    /// gives, naming both times on the clock. `None` when it is in time.
    ///
    /// The nights the clock moves, a time that comes twice counts both
    /// times, and one that is skipped counts at the end of the gap and as
    /// much later as it was into it: whichever of them the system took, a
    /// run it started in time runs.
    pub fn too_late<Tz: TimeZone>(&self, now: &DateTime<Tz>) -> Option<String> {
        // A clock set back a little just after the start changes nothing.
        // No more than that: a missed run started now, just before the next
        // time, would go out twice.
        let until = now.clone() + Duration::seconds(5);
        let today = now.naive_local().date();
        // A day of the week was due within the last seven days, and one more
        // for a clock that is about to be a day ahead.
        let (due, clock) = (-1..=8)
            .map(|back| today - Duration::days(back))
            .filter(|date| {
                let day = date.weekday().num_days_from_monday() as usize;
                self.days.contains(&Day::ALL[day])
            })
            .flat_map(|date| {
                self.times
                    .iter()
                    .map(move |time| date.and_time(time.naive()))
            })
            .flat_map(|clock| {
                let zone = now.timezone();
                let moments = match zone.from_local_datetime(&clock) {
                    LocalResult::Single(moment) => vec![moment],
                    LocalResult::Ambiguous(earlier, later) => vec![earlier, later],
                    // The first moment after the gap, and the time as if
                    // the clock had not moved yet.
                    LocalResult::None => {
                        let at = |clock| zone.from_local_datetime(&clock).earliest();
                        let after =
                            (1..=180).find_map(|minutes| at(clock + Duration::minutes(minutes)));
                        let unmoved =
                            at(clock - Duration::hours(3)).map(|m| m + Duration::hours(3));
                        after.into_iter().chain(unmoved).collect()
                    }
                };
                moments.into_iter().map(move |moment| (moment, clock))
            })
            .filter(|(moment, _)| *moment <= until)
            .max_by(|(one, _), (other, _)| one.cmp(other))?;
        let late = now.clone().signed_duration_since(due);
        (late > Duration::minutes(LATEST_START_MINUTES)).then(|| {
            format!(
                "too late: it was due at {} and could only start at {} (the computer was asleep, \
                 or the run before it was still going); a run more than {LATEST_START_MINUTES} minutes late is left out",
                clock.format("%Y-%m-%d %H:%M"),
                now.naive_local().format("%Y-%m-%d %H:%M")
            )
        })
    }

    /// [`Self::too_late`] now, on this computer's clock.
    pub fn too_late_here(&self) -> Option<String> {
        self.too_late(&chrono::Local::now())
    }
}

impl fmt::Display for DueTimes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.days.len() < Day::ALL.len() {
            let days: Vec<&str> = self.days.iter().map(|day| day.systemd()).collect();
            write!(f, "{} ", days.join(","))?;
        }
        let times: Vec<String> = self.times.iter().map(TimeOfDay::to_string).collect();
        f.write_str(&times.join(","))
    }
}

impl FromStr for DueTimes {
    type Err = ScheduleError;

    /// As it is shown; the days in any order and in any case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bad = || ScheduleError::BadDue(text.to_string());
        let mut words = text.split_whitespace();
        let (days, times) = match (words.next(), words.next(), words.next()) {
            (Some(times), None, _) => (None, times),
            (Some(days), Some(times), None) => (Some(days), times),
            _ => return Err(bad()),
        };
        let days = match days {
            None => Day::ALL.to_vec(),
            Some(days) => days
                .split(',')
                .map(|name| {
                    Day::ALL
                        .into_iter()
                        .find(|day| day.systemd().eq_ignore_ascii_case(name))
                        .ok_or_else(bad)
                })
                .collect::<Result<_, _>>()?,
        };
        let times = times
            .split(',')
            .map(|time| time.parse().map_err(|_| bad()))
            .collect::<Result<_, _>>()?;
        Ok(Self { days, times })
    }
}
