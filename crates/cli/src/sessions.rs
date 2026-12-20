//! `session list | ask | send | read | expect` (#161): a script the app
//! runs as a job drives the live sessions the user grants it, through the
//! running app's agent, with the job's token. The rules (the grant, the
//! paste's gates, the user's typing taking the session back) are the
//! core's (`enodix_core::script_sessions`); this only carries the calls and
//! prints what comes back, as JSON (`"format": 1`).

use std::io::Read;
use std::time::Duration;

use enodix_core::credentials::{AgentEndpoint, AgentError, AgentSessions, AgentToken};
use enodix_core::script_sessions::{GrantedSession, MAX_EXPECT_TIMEOUT_SECS};
use serde_json::json;

use crate::credentials::{data_folder, PRODUCT};
use crate::{option_and_value, option_value, print, unknown_option, Failure, END_OF_OPTIONS};

/// The exit status of an `expect` whose pattern did not show in time.
pub(crate) const TIMED_OUT_STATUS: u8 = 6;

/// `session <call> <arguments>`.
pub(crate) fn run(args: &[String]) -> Result<(), Failure> {
    let Some((call, rest)) = args.split_first() else {
        return Err(Failure::Usage(
            "session needs one of list, ask, send, read, expect".into(),
        ));
    };
    match call.as_str() {
        "list" => {
            values(rest, 0, 0, "session list takes no arguments")?;
            sessions_json(&connect()?.list().map_err(refused)?)
        }
        "ask" => {
            let hosts = values(rest, 0, usize::MAX, "")?;
            let hosts: Vec<String> = hosts.into_iter().map(str::to_string).collect();
            sessions_json(&connect()?.ask(&hosts).map_err(refused)?)
        }
        "send" => send(rest),
        "read" => {
            let [session] = values(rest, 1, 1, "session read needs a session")?[..] else {
                unreachable!("one value")
            };
            let session = session_id(session)?;
            let shown = connect()?.read(session).map_err(refused)?;
            print_json(&json!({"format": 1, "text": shown.text, "dropped": shown.dropped}))
        }
        "expect" => expect(rest),
        other => Err(Failure::Usage(format!(
            "unknown session call {other:?} (list, ask, send, read or expect)"
        ))),
    }
}

/// The values of `args` (after `--`, anything), between `least` and
/// `most` of them; no option is taken.
fn values<'a>(
    args: &'a [String],
    least: usize,
    most: usize,
    missing: &str,
) -> Result<Vec<&'a str>, Failure> {
    let mut values = Vec::new();
    let mut ended = false;
    for arg in args {
        if !ended && arg == END_OF_OPTIONS {
            ended = true;
        } else if !ended && arg.starts_with('-') {
            return Err(unknown_option(arg));
        } else {
            values.push(arg.as_str());
        }
    }
    if values.len() < least {
        return Err(Failure::Usage(missing.into()));
    }
    if values.len() > most {
        return Err(Failure::Usage(format!(
            "unexpected argument {:?}",
            values[most]
        )));
    }
    Ok(values)
}

/// `send <session> [--no-enter] [<text> | -]`: without a text, or with
/// `-`, the text is read from standard input (so that a password a script
/// types is never on a command line), less one line break at its end.
fn send(args: &[String]) -> Result<(), Failure> {
    let mut enter = true;
    let mut given: Vec<&str> = Vec::new();
    let mut ended = false;
    for arg in args {
        if !ended && arg == END_OF_OPTIONS {
            ended = true;
        } else if !ended && arg == "--no-enter" {
            enter = false;
        } else if !ended && arg.starts_with('-') && arg != "-" {
            return Err(unknown_option(arg));
        } else {
            given.push(arg);
        }
    }
    let (session, text) = match given[..] {
        [session] | [session, "-"] => (session, None),
        [session, text] => (session, Some(text.to_string())),
        [] => return Err(Failure::Usage("session send needs a session".into())),
        [_, _, extra, ..] => return Err(Failure::Usage(format!("unexpected argument {extra:?}"))),
    };
    let session = session_id(session)?;
    // Refused outside a job before anything is read.
    let sessions = connect()?;
    let text = match text {
        Some(text) => text,
        None => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|error| {
                    Failure::Error(format!("cannot read the text from standard input: {error}"))
                })?;
            let kept = text
                .strip_suffix("\r\n")
                .or_else(|| text.strip_suffix('\n'))
                .unwrap_or(&text)
                .len();
            text.truncate(kept);
            text
        }
    };
    let sent = sessions.send(session, &text, enter).map_err(refused)?;
    print_json(&json!({"format": 1, "lines": sent.lines}))
}

/// `expect <session> <pattern> [--timeout <seconds>]`.
fn expect(args: &[String]) -> Result<(), Failure> {
    let mut given: Vec<&str> = Vec::new();
    let mut timeout: Option<Duration> = None;
    let mut ended = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if ended || !arg.starts_with('-') {
            given.push(arg);
            continue;
        }
        if arg == END_OF_OPTIONS {
            ended = true;
            continue;
        }
        match option_and_value(arg) {
            ("--timeout", attached) => {
                if timeout.is_some() {
                    return Err(Failure::Usage("--timeout given twice".into()));
                }
                let value = option_value("--timeout", attached, &mut rest)?;
                timeout = Some(seconds(value)?);
            }
            _ => return Err(unknown_option(arg)),
        }
    }
    let [session, pattern] = given[..] else {
        return Err(Failure::Usage(match given.len() {
            0 | 1 => "session expect needs a session and a pattern".into(),
            _ => format!("unexpected argument {:?}", given[2]),
        }));
    };
    let session = session_id(session)?;
    match connect()?.expect(session, pattern, timeout) {
        Ok(shown) => {
            print_json(&json!({"format": 1, "text": shown.text, "dropped": shown.dropped}))
        }
        Err(AgentError::TimedOut(message)) => Err(Failure::Incomplete {
            status: TIMED_OUT_STATUS,
            message,
        }),
        Err(error) => Err(refused(error)),
    }
}

/// A timeout in seconds (a fraction is taken), above 0 and at most
/// [`MAX_EXPECT_TIMEOUT_SECS`].
fn seconds(value: &str) -> Result<Duration, Failure> {
    value
        .parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .filter(|seconds| *seconds <= MAX_EXPECT_TIMEOUT_SECS as f64)
        .map(Duration::from_secs_f64)
        .ok_or_else(|| {
            Failure::Usage(format!(
                "--timeout takes seconds, more than 0 and at most {MAX_EXPECT_TIMEOUT_SECS}, not {value:?}"
            ))
        })
}

fn session_id(text: &str) -> Result<u64, Failure> {
    text.parse::<u64>()
        .ok()
        .filter(|_| text.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or_else(|| {
            Failure::Usage(format!(
                "{text:?} is not a session (the number `session list` or `session ask` gives)"
            ))
        })
}

/// The running app's agent, asked with this job's token. Refused here,
/// before anything is asked, outside a job.
fn connect() -> Result<AgentSessions, Failure> {
    let Some(token) = AgentToken::from_environment() else {
        return Err(Failure::Error(format!(
            "a script reaches {PRODUCT}'s open sessions only when {PRODUCT} runs it as a job \
             (this process has no job's token)"
        )));
    };
    let endpoint = AgentEndpoint::for_data_folder(&data_folder()?);
    AgentSessions::connect_with(&endpoint, Some(token))
        .map_err(|error| Failure::Error(error.to_string()))?
        .ok_or_else(|| Failure::Error(format!("{PRODUCT} is not running")))
}

fn refused(error: AgentError) -> Failure {
    Failure::Error(error.to_string())
}

fn sessions_json(sessions: &[GrantedSession]) -> Result<(), Failure> {
    print_json(&json!({"format": 1, "sessions": sessions}))
}

fn print_json(value: &serde_json::Value) -> Result<(), Failure> {
    let mut text = serde_json::to_string(value)
        .map_err(|error| Failure::Error(format!("cannot write the answer: {error}")))?;
    text.push('\n');
    print(&text)
}
