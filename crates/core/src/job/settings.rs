//! The settings a job carries (#157): how long a host may stay quiet, how
//! long one command may take, how many hosts run at once. Each is optional:
//! what a job does not set comes from the host's platform definition (the
//! two times), then from the app.

use serde::{Deserialize, Serialize};

use super::{DEFAULT_COMMAND_LIMIT, DEFAULT_COMMAND_TIMEOUT, MAX_PARALLEL};
use crate::platform::MAX_TIMEOUT_SECONDS;

/// What a job sets for itself; saved with it. A job saved before these
/// existed sets none of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JobSettings {
    /// Seconds a host may show nothing more, without its prompt, before it
    /// fails (1 to [`MAX_TIMEOUT_SECONDS`]). Not set: the platform's, else
    /// [`DEFAULT_COMMAND_TIMEOUT`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quiet_timeout: Option<u64>,
    /// Seconds one command may go on showing output without getting back
    /// to the prompt (1 to [`MAX_TIMEOUT_SECONDS`]). Not set: the
    /// platform's, else [`DEFAULT_COMMAND_LIMIT`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_timeout: Option<u64>,
    /// How many hosts run at once (1 to [`MAX_PARALLEL`]). Not set: the
    /// plan's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallel: Option<usize>,
}

impl JobSettings {
    /// Whether the job sets nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Why a setting is out of range; `Ok` when every one set is fine.
    pub fn check(&self) -> Result<(), String> {
        for (what, seconds) in [
            ("the quiet time", self.quiet_timeout),
            ("the longest command", self.command_timeout),
        ] {
            if let Some(seconds) = seconds.filter(|s| !(1..=MAX_TIMEOUT_SECONDS).contains(s)) {
                return Err(format!(
                    "{what} is {seconds} seconds: it must be 1 to {MAX_TIMEOUT_SECONDS}"
                ));
            }
        }
        if let Some(parallel) = self.parallel.filter(|p| !(1..=MAX_PARALLEL).contains(p)) {
            return Err(format!(
                "{parallel} hosts at once: it must be 1 to {MAX_PARALLEL}"
            ));
        }
        Ok(())
    }
}

/// What a timeout comes from, by precedence: the job's own setting, the
/// platform definition's, the app's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TimeoutSource {
    Job,
    Platform,
    Default,
}

/// One timeout a host runs with, and where it comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timeout {
    pub seconds: u64,
    pub source: TimeoutSource,
}

/// The two times a host of a snippet or backup job runs with, as pre-flight
/// shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTimeouts {
    /// How long the host may stay quiet without its prompt.
    pub quiet: Timeout,
    /// How long one command may take.
    pub longest: Timeout,
}

impl HostTimeouts {
    /// The job's setting over the platform's over the app's.
    pub(super) fn resolve(pace: &super::Pace, settings: &JobSettings) -> Self {
        let pick = |job: Option<u64>, platform: Option<u64>, default: u64| match (job, platform) {
            (Some(seconds), _) => Timeout {
                seconds,
                source: TimeoutSource::Job,
            },
            (None, Some(seconds)) => Timeout {
                seconds,
                source: TimeoutSource::Platform,
            },
            (None, None) => Timeout {
                seconds: default,
                source: TimeoutSource::Default,
            },
        };
        Self {
            quiet: pick(
                settings.quiet_timeout,
                pace.quiet,
                DEFAULT_COMMAND_TIMEOUT.as_secs(),
            ),
            longest: pick(
                settings.command_timeout,
                pace.longest,
                DEFAULT_COMMAND_LIMIT.as_secs(),
            ),
        }
    }
}
