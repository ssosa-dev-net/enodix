//! A scripted router console behind a virtual serial port (#134), for the
//! jobs that run on serial consoles.
//!
//! It behaves as an IOS console line does: it says nothing until it gets
//! Enter, then asks `Username: ` and `Password: ` (the password never
//! echoed), and once logged in takes a few commands at `Switch>`:
//!
//! | line                  | effect                                         |
//! |-----------------------|------------------------------------------------|
//! | `enable`              | asks `Password: `; [`ENABLE_SECRET`] gives `Switch#` (nothing at `Switch#`) |
//! | `terminal length 0`   | prints nothing                                 |
//! | `show clock`          | prints [`CLOCK`]                               |
//! | `show running-config` | prints [`CONSOLE_CONFIG`]                      |
//! | `configure terminal`  | enters configuration mode: `Switch(config)#`, which `exit` or `end` leaves |
//! | `write memory`        | prints `[OK]`                                  |
//! | `hang`                | prints `working...` and no prompt              |
//! | `pause <ms>`          | prints nothing for `<ms>` milliseconds, then the prompt |
//! | `exit`, `logout`      | logs out: prints [`LOGGED_OUT`], then waits for Enter again |
//! | other                 | prints an IOS error line                       |
//!
//! It can show a log message after a prompt, without the prompt again
//! ([`TestConsole::log_after`], #513).
//!
//! Like a real console, closing the port does not log out: the next
//! session on the port finds it logged in, at its prompt. Logins, logouts,
//! enable secrets and every line taken (with the open of the port it came
//! in on) are kept for the tests to read.

use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use super::line::read_within;
use super::serial::VirtualDevice;
use super::telnet::{AFTER_LOGIN, LOG_DELAY};
use super::{PASSWORD, USERNAME};

/// The secret the console's `enable` asks for.
pub const ENABLE_SECRET: &str = "console enable";
/// What `show clock` prints.
pub const CLOCK: &str = "*12:00:00.000 UTC Thu Dec 3 2026";
/// What `show running-config` prints, lines ending in CR LF.
pub const CONSOLE_CONFIG: &str =
    "hostname Switch\r\n!\r\nline con 0\r\n logging synchronous\r\n!\r\nend\r\n";
/// What the console prints once logged out.
pub const LOGGED_OUT: &str = "Switch con0 is now available\r\n\r\nPress RETURN to get started.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Waiting for Enter.
    Idle,
    Username,
    Password,
    /// Logged in; privileged or not.
    Exec,
    EnablePassword,
}

/// What the console has seen.
#[derive(Debug)]
struct Seen {
    stage: Stage,
    privileged: bool,
    /// In configuration mode (`configure terminal`).
    configuring: bool,
    /// The username being logged in with.
    username: String,
    logins: Vec<(String, String)>,
    enables: Vec<String>,
    logouts: usize,
    /// Each line taken while logged in, with the number of the port's open
    /// it came in on (from 1).
    lines: Vec<(usize, String)>,
    /// How often Enter alone came while logged in.
    enters: usize,
    /// The log messages, each with the line it comes after.
    logs: Vec<(String, String)>,
    /// The same for those that come in one piece with the prompt.
    logs_at_once: Vec<(String, String)>,
}

/// A console on a virtual serial port, served on a thread of its own.
pub struct TestConsole {
    seen: Arc<Mutex<Seen>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TestConsole {
    /// Serves the console at the other end of `device`'s port, logged out.
    pub fn start(device: VirtualDevice) -> Self {
        let seen = Arc::new(Mutex::new(Seen {
            stage: Stage::Idle,
            privileged: false,
            configuring: false,
            username: String::new(),
            logins: Vec::new(),
            enables: Vec::new(),
            logouts: 0,
            lines: Vec::new(),
            enters: 0,
            logs: Vec::new(),
            logs_at_once: Vec::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let seen = seen.clone();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("test console".into())
                .spawn(move || serve(&device, &seen, &stop))
                .unwrap()
        };
        Self {
            seen,
            stop,
            thread: Some(thread),
        }
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Each login attempt: the username and password received.
    pub fn logins(&self) -> Vec<(String, String)> {
        self.seen().logins.clone()
    }

    /// Each secret `enable` received.
    pub fn enables(&self) -> Vec<String> {
        self.seen().enables.clone()
    }

    /// How many times it was logged out.
    pub fn logouts(&self) -> usize {
        self.seen().logouts
    }

    /// Whether it is logged in now.
    pub fn logged_in(&self) -> bool {
        matches!(self.seen().stage, Stage::Exec | Stage::EnablePassword)
    }

    /// From now on, a moment after the prompt that follows `line` (the
    /// login: [`AFTER_LOGIN`]), the console shows `message` on a line of its
    /// own, and no prompt after it, as IOS does without `logging
    /// synchronous`.
    pub fn log_after(&self, line: &str, message: &str) {
        self.seen().logs.push((line.into(), message.into()));
    }

    /// The same, but `message` comes in one piece with the prompt.
    pub fn log_with(&self, line: &str, message: &str) {
        self.seen().logs_at_once.push((line.into(), message.into()));
    }

    /// How often Enter alone was pressed while it was logged in.
    pub fn enters(&self) -> usize {
        self.seen().enters
    }

    /// Every line taken while logged in, with the open it came in on.
    pub fn lines(&self) -> Vec<(usize, String)> {
        self.seen().lines.clone()
    }
}

impl Drop for TestConsole {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Serves each open of the port in turn, until stopped.
fn serve(device: &VirtualDevice, seen: &Mutex<Seen>, stop: &AtomicBool) {
    let mut served = 0;
    while !stop.load(Ordering::SeqCst) {
        let opened = device.opened().len();
        if opened == served || !device.is_open() {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        served = opened;
        let Ok(stream) = device.line() else {
            continue;
        };
        serve_open(stream, served, seen, stop);
    }
}

/// Serves one open of the port until the session closes it.
fn serve_open(mut stream: TcpStream, open: usize, seen: &Mutex<Seen>, stop: &AtomicBool) {
    let mut line = Vec::new();
    let mut buffer = [0; 1024];
    while !stop.load(Ordering::SeqCst) {
        // Never on a read timeout: on Windows one that ran out just as bytes
        // came failed the read, the console took that for the end of the
        // line, and the login answer it was sent got no reply
        // (`support::line`, #394, #255).
        let count = match read_within(&stream, &mut buffer, Duration::from_millis(20)) {
            Ok(None) => continue,
            Ok(Some(count)) if count > 0 => count,
            _ => return,
        };
        for &byte in &buffer[..count] {
            match byte {
                b'\r' => {
                    let text = String::from_utf8_lossy(&line).into_owned();
                    line.clear();
                    let (mut reply, logged) = {
                        let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                        let after = match seen.stage {
                            Stage::Password => AFTER_LOGIN,
                            Stage::Exec => text.trim(),
                            _ => "(no prompt yet)",
                        };
                        let logged = messages(&seen.logs, after);
                        let at_once = messages(&seen.logs_at_once, after).concat();
                        let mut reply = answer(&mut seen, open, &text);
                        reply.push_str(&at_once);
                        (reply, logged)
                    };
                    // The echo at once, the prompt after the pause.
                    if text.trim().starts_with("pause ") {
                        let echoed = reply
                            .find(
                                "
",
                            )
                            .map_or(0, |at| at + 2);
                        if stream.write_all(&reply.as_bytes()[..echoed]).is_err() {
                            return;
                        }
                        reply.drain(..echoed);
                        std::thread::sleep(super::telnet::pause_of(&text));
                    }
                    if stream.write_all(reply.as_bytes()).is_err() {
                        return;
                    }
                    for message in logged {
                        std::thread::sleep(LOG_DELAY);
                        if stream.write_all(message.as_bytes()).is_err() {
                            return;
                        }
                    }
                }
                b'\n' | 0 => {}
                _ => line.push(byte),
            }
        }
    }
}

/// The messages of `logs` that come after `line`, as the console shows them.
fn messages(logs: &[(String, String)], line: &str) -> Vec<String> {
    logs.iter()
        .filter(|(after, _)| after == line)
        .map(|(_, message)| format!("\r\n{message}\r\n"))
        .collect()
}

/// What the console says to `line` (Enter ended it), and how it moves on.
fn answer(seen: &mut Seen, open: usize, line: &str) -> String {
    let prompt = |seen: &Seen| {
        if seen.configuring {
            "Switch(config)#"
        } else if seen.privileged {
            "Switch#"
        } else {
            "Switch>"
        }
    };
    match seen.stage {
        Stage::Idle => {
            seen.stage = Stage::Username;
            "\r\n\r\nUser Access Verification\r\n\r\nUsername: ".into()
        }
        Stage::Username => {
            seen.username = line.to_string();
            seen.stage = Stage::Password;
            format!("{line}\r\nPassword: ")
        }
        Stage::Password => {
            let username = std::mem::take(&mut seen.username);
            let ok = username == USERNAME && line == PASSWORD;
            seen.logins.push((username, line.to_string()));
            if ok {
                seen.stage = Stage::Exec;
                format!("\r\n{}", prompt(seen))
            } else {
                seen.stage = Stage::Username;
                "\r\n% Login invalid\r\n\r\nUsername: ".into()
            }
        }
        Stage::EnablePassword => {
            seen.enables.push(line.to_string());
            seen.stage = Stage::Exec;
            if line == ENABLE_SECRET {
                seen.privileged = true;
                format!("\r\n{}", prompt(seen))
            } else {
                format!("\r\n% Access denied\r\n\r\n{}", prompt(seen))
            }
        }
        Stage::Exec => {
            let command = line.trim();
            if command.is_empty() {
                seen.enters += 1;
            } else {
                seen.lines.push((open, command.to_string()));
            }
            let echo = format!("{line}\r\n");
            let said = match command {
                "" => String::new(),
                // Already privileged: nothing to ask, as on IOS.
                "enable" if seen.privileged => String::new(),
                "enable" => {
                    seen.stage = Stage::EnablePassword;
                    return format!("{echo}Password: ");
                }
                "terminal length 0" => String::new(),
                "configure terminal" => {
                    seen.configuring = true;
                    String::new()
                }
                "exit" | "end" if seen.configuring => {
                    seen.configuring = false;
                    String::new()
                }
                "write memory" => "[OK]\r\n".into(),
                "hang" => return format!("{echo}working..."),
                pause if pause.starts_with("pause ") => String::new(),
                "show clock" => format!("{CLOCK}\r\n"),
                "show running-config" => CONSOLE_CONFIG.into(),
                "exit" | "logout" => {
                    seen.stage = Stage::Idle;
                    seen.privileged = false;
                    seen.logouts += 1;
                    return format!("{echo}\r\n{LOGGED_OUT}\r\n");
                }
                _ => "% Invalid input detected at '^' marker.\r\n".into(),
            };
            format!("{echo}{said}\r\n{}", prompt(seen))
        }
    }
}
