//! The serial transport: a console port on a local serial line, such as a
//! USB serial adapter's COM port.
//!
//! The port is driven through the `serialport` crate's blocking interface,
//! not an async one (the async serial crates have known Windows issues).
//! Each open port has a dedicated reader thread that feeds the async
//! runtime: it waits until flow control has room ([`Flow::room_to_read`]),
//! reads with a short timeout ([`SERIAL_POLL`]) and passes what came on. A
//! second thread writes typed input and sends breaks, in order, so a line
//! held back by flow control never stops reading, nor the session taking
//! commands.
//!
//! The bytes go through unchanged both ways: the device echoes, and Enter
//! is a bare CR as consoles expect. A serial line has no window size.
//!
//! The console's login questions are the user's to answer, unless the
//! host's settings have the session answer them from its credential
//! profile (#131, [`super::login_answer`]).
//!
//! [`SerialPorts`] is the seam to the system: [`SystemSerialPorts`] is the
//! real one; tests put a virtual port pair behind it.

use std::future::Future;
use std::io;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, Notify};

use super::login_answer;
use super::modem::{cancel_sequence, OfferWatch, Transfer};
use super::output::Flow;
use super::{CloseReason, Command, Link, OpenError, SessionEvent, SessionState, TransferError};
use crate::workspace::{
    FlowControl, Parity, DEFAULT_BAUD_RATE, DEFAULT_DATA_BITS, DEFAULT_STOP_BITS,
};

/// How long a [`SerialLine`] read or write waits at most, so that the
/// threads driving a port notice in time that the session has ended.
pub const SERIAL_POLL: Duration = Duration::from_millis(100);

/// How long a break holds the line: long enough for devices that look for
/// one while booting (Cisco ROMMON, Juniper) to see it.
pub const BREAK_DURATION: Duration = Duration::from_millis(500);

/// How much is read from the port at a time.
const READ_SIZE: usize = 4096;

/// How long closing waits for typed input still queued to go out.
const CLOSE_FLUSH: Duration = Duration::from_secs(2);

/// A serial port and the line parameters to open it with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialTarget {
    /// The port as the system names it: `COM3`, `/dev/ttyUSB0`.
    pub port: String,
    pub parameters: SerialParameters,
}

/// The form a serial port's name has on a system (#90). The name is
/// checked before the driver is asked to open it: on Windows the driver
/// opens any path it is given that starts with a backslash (a network path
/// would sign in to the server it names), and on Unix any file.
///
/// Both rules are plain text rules, the same on every system: the
/// workspace is checked against both (one file serves Windows and Linux
/// computers alike), and the port is opened only if this system's rule
/// takes it. The check is on the name's form, not on what is plugged in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortNameRule {
    /// A bare device name with no `\`, `/` or `:` (`COM3`, a com0com
    /// pair's `CNCA0`), or that name after the `\\.\` prefix.
    Windows,
    /// `/dev/tty<name>`, `/dev/cu<name>`, `/dev/pts/<number>` or
    /// `/dev/serial/*`, with no `..` in the path. Not `/dev/tty`, a
    /// `/dev/tty` with digits only (the virtual consoles) or `/dev/pts/ptmx`,
    /// which are terminals but no serial ports, and at most
    /// [`MAX_PORT_NAME_LEN`] bytes long. Once open it must also be a
    /// terminal.
    Unix,
}

/// The Unix places a serial port's device is found.
const UNIX_PORT_PLACES: [&str; 4] = ["/dev/tty", "/dev/cu", "/dev/pts/", "/dev/serial/"];

/// The longest a port's name may be, in bytes: far more than any real one
/// (`/dev/serial/by-path/…` names run to about 90), far less than a path's
/// limit, so that a name is never a problem for what reads it.
pub const MAX_PORT_NAME_LEN: usize = 256;

impl PortNameRule {
    /// The rule of the system the app runs on.
    pub fn this_system() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }

    /// What is wrong with `name` as a port's name under this rule, if
    /// anything: a sentence that says what a port name looks like.
    pub fn problem(self, name: &str) -> Option<String> {
        if name.len() > MAX_PORT_NAME_LEN {
            return Some(format!(
                "a serial port's name is at most {MAX_PORT_NAME_LEN} bytes long, this one has {}",
                name.len()
            ));
        }
        let fits = match self {
            Self::Windows => windows_port_name(name),
            Self::Unix => unix_port_name(name),
        };
        (!fits).then(|| match self {
            Self::Windows => format!(
                "`{}` is not the name of a serial port: on Windows a port is named like COM3 or \\\\.\\COM3",
                name.escape_debug()
            ),
            Self::Unix => format!(
                "`{}` is not the name of a serial port: a port is a device such as /dev/ttyUSB0, /dev/cu.usbserial or /dev/serial/by-id/… (not /dev/tty, a virtual console such as /dev/tty1, or /dev/pts/ptmx)",
                name.escape_debug()
            ),
        })
    }

    /// Whether `name` is a port's name on some system: what a workspace
    /// may hold.
    pub fn fits_any(name: &str) -> bool {
        name.len() <= MAX_PORT_NAME_LEN && (windows_port_name(name) || unix_port_name(name))
    }
}

fn windows_port_name(name: &str) -> bool {
    let device = name.strip_prefix(r"\\.\").unwrap_or(name);
    !device.is_empty()
        // `.` and `..` are folders, not devices.
        && !device.chars().all(|c| c == '.')
        && device.chars().all(|c| {
            !c.is_control()
                && !c.is_whitespace()
                && !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
}

fn unix_port_name(name: &str) -> bool {
    let place = UNIX_PORT_PLACES
        .iter()
        .find(|place| name.starts_with(*place));
    let Some(place) = place else {
        return false;
    };
    let rest = &name[place.len()..];
    let device_ok = match *place {
        // `/dev/tty` is the controlling terminal of the app itself, and
        // `/dev/tty0` to `/dev/tty63` are the Linux virtual consoles
        // (digits only: refused whatever the number). A serial device has
        // a name after it, such as `ttyUSB0` or `tty.usbserial-A10K`, and is
        // not a folder.
        "/dev/tty" => {
            !rest.is_empty() && !rest.bytes().all(|b| b.is_ascii_digit()) && !rest.contains('/')
        }
        // `/dev/cu` alone is no device.
        "/dev/cu" => !rest.is_empty() && !rest.contains('/'),
        // A pty slave is a number; `/dev/pts/ptmx` opens a new pty master.
        "/dev/pts/" => !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()),
        // `/dev/serial/` is a folder: a device is under it.
        _ => !rest.is_empty(),
    };
    device_ok && !name.split('/').any(|part| part == "..") && !name.chars().any(char::is_control)
}

/// Serial line parameters. The default is 9600 8N1 without flow control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialParameters {
    pub baud_rate: u32,
    /// 5 to 8.
    pub data_bits: u8,
    pub parity: Parity,
    /// 1 or 2.
    pub stop_bits: u8,
    pub flow_control: FlowControl,
}

impl Default for SerialParameters {
    fn default() -> Self {
        Self {
            baud_rate: DEFAULT_BAUD_RATE,
            data_bits: DEFAULT_DATA_BITS,
            parity: Parity::None,
            stop_bits: DEFAULT_STOP_BITS,
            flow_control: FlowControl::None,
        }
    }
}

impl SerialParameters {
    /// What is wrong with these parameters for any port, if anything.
    fn problem(&self) -> Option<&'static str> {
        if self.baud_rate == 0 {
            Some("the baud rate must be a positive whole number")
        } else if !(5..=8).contains(&self.data_bits) {
            Some("data bits must be a number from 5 to 8")
        } else if !(1..=2).contains(&self.stop_bits) {
            Some("stop bits must be 1 or 2")
        } else {
            None
        }
    }
}

/// A serial port the system has, as the port list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialPortInfo {
    /// What to open it by: `COM3`, `/dev/ttyUSB0`.
    pub name: String,
    /// The adapter, as its driver names it (`Prolific USB-to-Serial Comm
    /// Port`); empty if nothing says.
    pub description: String,
    pub kind: SerialPortKind,
}

/// How a serial port is attached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SerialPortKind {
    #[serde(rename_all = "camelCase")]
    Usb {
        vendor_id: u16,
        product_id: u16,
        manufacturer: Option<String>,
        serial_number: Option<String>,
    },
    Pci,
    Bluetooth,
    Unknown,
}

/// The system's serial ports: what there is, and opening one.
pub trait SerialPorts: Send + Sync {
    /// The ports there are now, in any order.
    fn list(&self) -> io::Result<Vec<SerialPortInfo>>;

    /// Opens the port called `port` with `parameters`. A port that does not
    /// exist (or is in use) is an error saying so.
    fn open(&self, port: &str, parameters: &SerialParameters) -> io::Result<Box<dyn SerialLine>>;
}

/// An open serial port. Reads and writes wait at most about
/// [`SERIAL_POLL`]; an error from any call means the port no longer works
/// (the adapter was unplugged, say).
pub trait SerialLine: Send {
    /// Reads what has arrived, waiting at most about [`SERIAL_POLL`] for
    /// something: `Ok(0)` if nothing came.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize>;

    /// Writes some of `bytes`, waiting at most about [`SERIAL_POLL`]: how
    /// many went out, `Ok(0)` if the line took none (flow control holds it
    /// back).
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize>;

    /// Puts the line in the break state (`on`) or takes it out.
    fn set_break(&mut self, on: bool) -> io::Result<()>;

    /// Whether the port still works, without reading from it.
    fn check(&mut self) -> io::Result<()>;

    /// Another handle on the same open port, for writing on one thread
    /// while another reads.
    fn try_clone(&self) -> io::Result<Box<dyn SerialLine>>;
}

/// The serial ports of this computer, through the `serialport` crate.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemSerialPorts;

impl SerialPorts for SystemSerialPorts {
    fn list(&self) -> io::Result<Vec<SerialPortInfo>> {
        Ok(serialport::available_ports()?
            .into_iter()
            .map(port_info)
            .collect())
    }

    fn open(&self, port: &str, parameters: &SerialParameters) -> io::Result<Box<dyn SerialLine>> {
        let unsupported = |what: &str| io::Error::new(io::ErrorKind::Unsupported, what.to_string());
        let parity = match parameters.parity {
            Parity::None => serialport::Parity::None,
            Parity::Odd => serialport::Parity::Odd,
            Parity::Even => serialport::Parity::Even,
            Parity::Mark | Parity::Space => {
                return Err(unsupported(
                    "mark and space parity are not supported; use none, odd or even",
                ))
            }
        };
        let data_bits = match parameters.data_bits {
            5 => serialport::DataBits::Five,
            6 => serialport::DataBits::Six,
            7 => serialport::DataBits::Seven,
            8 => serialport::DataBits::Eight,
            _ => return Err(unsupported("data bits must be a number from 5 to 8")),
        };
        let stop_bits = match parameters.stop_bits {
            1 => serialport::StopBits::One,
            2 => serialport::StopBits::Two,
            _ => return Err(unsupported("stop bits must be 1 or 2")),
        };
        let flow_control = match parameters.flow_control {
            FlowControl::None => serialport::FlowControl::None,
            FlowControl::Hardware => serialport::FlowControl::Hardware,
            FlowControl::Software => serialport::FlowControl::Software,
        };
        // Only a port's name reaches the driver (#90), whoever asks.
        if let Some(problem) = PortNameRule::this_system().problem(port) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, problem));
        }
        let opened = serialport::new(port, parameters.baud_rate)
            .data_bits(data_bits)
            .parity(parity)
            .stop_bits(stop_bits)
            .flow_control(flow_control)
            .timeout(SERIAL_POLL)
            // Like terminal programs do: some console cables and devices
            // only talk while DTR (and RTS) are up.
            .dtr_on_open(true)
            .open_native()?;
        // A device under the port places that is no terminal is closed
        // again (dropping it) and refused.
        #[cfg(unix)]
        must_be_a_terminal(std::os::fd::AsRawFd::as_raw_fd(&opened), port)?;
        let mut opened: Box<dyn serialport::SerialPort> = Box::new(opened);
        // Best effort, as the driver does for DTR: a line without modem
        // lines (a pseudo terminal, such as a console forwarded by `socat
        // pty,...`) refuses it (ENOTTY) and is still a working line (#58).
        if parameters.flow_control != FlowControl::Hardware {
            let _ = opened.write_request_to_send(true);
        }
        Ok(Box::new(SystemLine(opened)))
    }
}

fn port_info(port: serialport::SerialPortInfo) -> SerialPortInfo {
    let (description, kind) = match port.port_type {
        serialport::SerialPortType::UsbPort(usb) => (
            usb.product
                .clone()
                .or_else(|| usb.manufacturer.clone())
                .unwrap_or_default(),
            SerialPortKind::Usb {
                vendor_id: usb.vid,
                product_id: usb.pid,
                manufacturer: usb.manufacturer,
                serial_number: usb.serial_number,
            },
        ),
        serialport::SerialPortType::PciPort => (String::new(), SerialPortKind::Pci),
        serialport::SerialPortType::BluetoothPort => {
            ("Bluetooth".to_string(), SerialPortKind::Bluetooth)
        }
        serialport::SerialPortType::Unknown => (String::new(), SerialPortKind::Unknown),
    };
    SerialPortInfo {
        // The name without anything the driver appends, e.g. "(COM3)".
        description: description
            .trim()
            .trim_end_matches(&format!("({})", port.port_name))
            .trim()
            .to_string(),
        name: port.port_name,
        kind,
    }
}

/// Refuses an open descriptor that is not a terminal (#90).
#[cfg(unix)]
fn must_be_a_terminal(fd: std::os::fd::RawFd, port: &str) -> io::Result<()> {
    // SAFETY: isatty only reads the descriptor's state.
    if unsafe { libc::isatty(fd) } == 1 {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "`{}` is not a serial port: it opened, but is not a terminal device",
                port.escape_debug()
            ),
        ))
    }
}

/// A port opened through the `serialport` crate.
struct SystemLine(Box<dyn serialport::SerialPort>);

impl SerialLine for SystemLine {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buffer) {
            Ok(0) => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the port was closed",
            )),
            Ok(count) => Ok(count),
            // Nothing arrived. Some drivers keep timing out on a removed
            // adapter instead of failing: ask the port whether it is there.
            Err(error) if is_timeout(&error) => self.check().map(|()| 0),
            Err(error) => Err(error),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self.0.write(bytes) {
            Err(error) if is_timeout(&error) => self.check().map(|()| 0),
            other => other,
        }
    }

    fn set_break(&mut self, on: bool) -> io::Result<()> {
        if on {
            self.0.set_break()?;
        } else {
            self.0.clear_break()?;
        }
        Ok(())
    }

    fn check(&mut self) -> io::Result<()> {
        self.0.bytes_to_read()?;
        Ok(())
    }

    fn try_clone(&self) -> io::Result<Box<dyn SerialLine>> {
        Ok(Box::new(SystemLine(self.0.try_clone()?)))
    }
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

/// The detected ports in the order people number them: `COM3` before
/// `COM10`.
pub(super) fn sorted(mut ports: Vec<SerialPortInfo>) -> Vec<SerialPortInfo> {
    ports.sort_by_cached_key(|port| natural_key(&port.name));
    ports
}

/// `name` split into text and numbers, so numbers compare by value.
fn natural_key(name: &str) -> Vec<(String, u64)> {
    let mut key = Vec::new();
    let mut text = String::new();
    let mut digits = String::new();
    for char in name.chars() {
        if char.is_ascii_digit() {
            digits.push(char);
        } else {
            if !digits.is_empty() {
                key.push((
                    std::mem::take(&mut text),
                    digits.parse().unwrap_or(u64::MAX),
                ));
                digits.clear();
            }
            text.extend(char.to_lowercase());
        }
    }
    key.push((text, digits.parse().unwrap_or(0)));
    key
}

/// What the writer thread does, in order.
enum Job {
    /// Counted against the session's input until written (#98).
    Write(super::Input),
    Break,
}

/// Runs one serial session over `link` until it ends.
pub(super) async fn run(
    target: SerialTarget,
    ports: Arc<dyn SerialPorts>,
    link: &mut Link,
) -> CloseReason {
    // As typed or saved: surrounding blanks are not part of a port's name.
    let port = target.port.trim().to_string();
    let failed = |reason: String| {
        CloseReason::Failed(OpenError::SerialPort {
            port: port.clone(),
            reason,
        })
    };
    if port.is_empty() {
        return failed("no port was given".into());
    }
    if let Some(problem) = target.parameters.problem() {
        return failed(problem.into());
    }

    // Opening can take a while in a driver: off the runtime's threads.
    let (_prompter, _asker, replies) = link.askers();
    let name = port.clone();
    let parameters = target.parameters;
    let mut opening = tokio::task::spawn_blocking(move || {
        let reader = ports.open(&name, &parameters)?;
        let writer = reader.try_clone()?;
        Ok::<_, io::Error>((reader, writer))
    });
    let (reader, writer) = tokio::select! {
        opened = &mut opening => match opened {
            Ok(Ok(lines)) => lines,
            Ok(Err(error)) => return failed(open_failure(&error)),
            Err(error) => return failed(error.to_string()),
        },
        () = link.close_requested(&replies) => {
            // Let the open finish and close what it opened, so the port is
            // free once the session says it closed.
            let _ = tokio::time::timeout(CLOSE_FLUSH, opening).await;
            return CloseReason::ClosedLocally;
        }
    };

    // Both threads hold `finished` until they have closed their handle of
    // the port: once it reports closed, the port is closed too. (Not a
    // parameter of `read_port` or `write_port`: parameters drop last first,
    // so it went before the port's handle, and the session said closed while
    // the port was still open, #382.)
    let (finished_tx, mut finished) = mpsc::channel::<()>(1);
    let (output_tx, mut output) = mpsc::unbounded_channel();
    let flow = link.flow();
    let reading = finished_tx.clone();
    let spawned = thread::Builder::new()
        .name(format!("serial reader {port}"))
        .spawn(move || {
            read_port(reader, &flow, &output_tx);
            // Only once its handle of the port is closed (#382).
            drop(reading);
        });
    if let Err(error) = spawned {
        return failed(format!("cannot start reading it: {error}"));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let (jobs, queued) = std_mpsc::channel();
    let jobs = Writer {
        jobs,
        pending: Arc::new(AtomicUsize::new(0)),
    };
    let written = Arc::new(Notify::new());
    let (write_failed_tx, mut write_failed) = mpsc::unbounded_channel();
    let stopping = stop.clone();
    let done = (jobs.pending.clone(), written.clone());
    let spawned = thread::Builder::new()
        .name(format!("serial writer {port}"))
        .spawn(move || {
            write_port(writer, &queued, &write_failed_tx, &stopping, &done);
            // Only once its handle of the port is closed (#382).
            drop(finished_tx);
        });
    if let Err(error) = spawned {
        // Dropping `output` stops the reader; wait until it let go.
        drop(output);
        let _ = tokio::time::timeout(CLOSE_FLUSH, finished.recv()).await;
        return failed(format!("cannot start writing to it: {error}"));
    }

    link.state(SessionState::Connected);
    let lost = |error: io::Error| CloseReason::PortLost {
        port: port.clone(),
        reason: error.to_string(),
    };
    // An XMODEM, YMODEM or ZMODEM transfer (#47, #135): while it runs, what
    // the device sends is its, and typed input and breaks wait in `held`.
    let mut transfer: Option<Box<Transfer>> = None;
    // A transfer asked for while input was still queued for the port: it
    // starts once that is written, so nothing typed before it lands in its
    // stream.
    let mut starting: Option<Box<Transfer>> = None;
    // A device's `sz` or `rz` starting, offered to the user (#135).
    let mut offers = OfferWatch::default();
    let mut held: Vec<Job> = Vec::new();
    let mut login = link
        .login_answers_now()
        .and_then(|answers| link.login_watch(answers, &port, 0));
    let reason = loop {
        if jobs.idle() {
            if let Some(mut new) = starting.take() {
                new.start(Instant::now());
                transfer = Some(new);
            } else if let Some(running) = &mut transfer {
                // What it said is written: it reads on in what the device
                // sent.
                running.read_on(Instant::now());
            }
            if !pump(&mut transfer, &mut held, &jobs, link) {
                break CloseReason::ClosedLocally;
            }
        }
        // While a transfer runs, what the device sent is taken only once
        // all it sent before is read and all the transfer said is written:
        // a device that never takes what it asks for cannot make the
        // session hold more and more (the reader stops at the window of
        // flow control).
        //
        // While a transfer runs or waits to start, the writer finishing
        // always wakes the loop (each job finished leaves one wakeup, so at
        // most one turn more). Armed only while not idle, the writer could
        // finish between the checks above and here: then neither the read
        // nor this wait was armed, and what the device sent lay unread until
        // the transfer's timeout (10 s, then a retry that lrzsz took for the
        // answer to its next block, #382).
        let may_take = transfer
            .as_ref()
            .is_none_or(|running| running.wants_input() && jobs.idle());
        let waiting = transfer.is_some() || starting.is_some();
        let offer_due = offers.deadline().map(tokio::time::Instant::from_std);
        let deadline = transfer
            .as_ref()
            .map(|transfer| tokio::time::Instant::from_std(transfer.deadline()));
        // Ended once done, and at a lock of the vault (#355).
        if login.as_ref().is_some_and(|watch| !watch.watching()) || link.login_locked() {
            login = None;
        }
        link.login_waits(login.as_ref().and_then(login_answer::LoginWatch::waits));
        let login_due = login.as_ref().and_then(login_answer::LoginWatch::deadline);
        let logged = link.once_logged();
        tokio::select! {
            answerable = async {
                logged.await;
                login_answer::answerable(login.as_ref()).await
            }, if login_due.is_some() && transfer.is_none() => {
                if link.typed_waits() {
                    continue;
                }
                // Never an answer after a lock of the vault (#355), nor by
                // a definition whose approval was taken back or cannot be
                // read (#211).
                let locked = link.login_locked();
                if locked {
                    login = None;
                } else if let Some(watch) = &mut login {
                    watch.found(&answerable, Instant::now());
                }
                if let Some(why) = answerable.why_not().filter(|_| !locked) {
                    link.say(&why);
                }
                let due = login
                    .as_mut()
                    .and_then(|watch| watch.due(Instant::now()));
                if let Some((answer, answered)) = due {
                    // The device echoes what it shows; the session never.
                    // Moved, not copied: the writer wipes it once written.
                    let mut bytes = link.login_input(&answer);
                    let bytes = std::mem::take(&mut *bytes);
                    let _ = jobs.send(Job::Write(super::Input::free(bytes)));
                    link.report(SessionEvent::LoginAnswered(answered));
                }
                let held = login.as_mut().and_then(login_answer::LoginWatch::held);
                if let Some(reason) = held.and_then(|why| link.login_held(why)) {
                    break reason;
                }
            }
            command = link.command() => match command {
                Command::Write(bytes) if transfer.is_some() || starting.is_some() => {
                    held.push(Job::Write(bytes));
                }
                Command::Break if transfer.is_some() || starting.is_some() => {
                    held.push(Job::Break);
                }
                Command::Write(bytes) => {
                    if let Some(watch) = &mut login {
                        watch.typed(&bytes.bytes);
                    }
                    let _ = jobs.send(Job::Write(bytes));
                }
                Command::Break => {
                    let _ = jobs.send(Job::Break);
                }
                Command::Transfer { transfer: new, reply } => {
                    if transfer.is_some() || starting.is_some() {
                        let _ = reply.send(Err(TransferError::Running));
                    } else {
                        offers.started();
                        let _ = reply.send(Ok(()));
                        // It writes to the device: what that shows next
                        // may answer it.
                        if let Some(watch) = &mut login {
                            watch.interrupted();
                        }
                        starting = Some(new);
                    }
                }
                Command::CancelTransfer => {
                    if let Some(mut new) = starting.take() {
                        // Never started: ended here (the device is told,
                        // as it may be waiting).
                        new.cancel();
                        transfer = Some(new);
                    } else if let Some(transfer) = &mut transfer {
                        transfer.cancel();
                    }
                }
                Command::AnswerTransfer { question, yes } => {
                    if let Some(transfer) = &mut transfer {
                        transfer.answer(question, yes, Instant::now());
                    }
                }
                Command::RefuseZmodem => {
                    if transfer.is_none()
                        && starting.is_none()
                        && offers.refused(Instant::now())
                    {
                        let _ = jobs.send(Job::Write(super::Input::free(cancel_sequence())));
                    }
                }
                // A serial line has no window size, and asks nothing.
                Command::Resize(_)
                | Command::Answer(_)
                | Command::HostKey(_)
                | Command::AgentForwarding(_)
                | Command::RemoteForward(_)
                | Command::OpenChannel { .. } => {}
                Command::Close => break CloseReason::ClosedLocally,
            },
            read = output.recv(), if may_take => match read {
                Some(Ok(bytes)) => match &mut transfer {
                    Some(transfer) => {
                        // Consumed here: the terminal never sees it.
                        link.flow().acknowledge(bytes.len());
                        transfer.received(&bytes, Instant::now());
                    }
                    None => {
                        if let Some(watch) = &mut login {
                            watch.output(&link.text_of(&bytes), Instant::now());
                        }
                        let offer = offers.output(&bytes, Instant::now());
                        if !link.forward_counted(bytes) {
                            break CloseReason::ClosedLocally;
                        }
                        if offers.take_closed() {
                            link.report(SessionEvent::ZmodemOfferClosed);
                        }
                        if let Some(direction) = offer {
                            link.report(SessionEvent::ZmodemOffer(direction));
                        }
                    }
                },
                Some(Err(error)) => break lost(error),
                None => break lost(io::Error::other("reading it stopped")),
            },
            // An open offer closes once the device stayed quiet.
            () = sleep_until(offer_due), if offer_due.is_some() => {
                offers.tick(Instant::now());
                if offers.take_closed() {
                    link.report(SessionEvent::ZmodemOfferClosed);
                }
            }
            () = sleep_until(deadline), if deadline.is_some() => {
                if let Some(transfer) = &mut transfer {
                    transfer.tick(Instant::now());
                }
            },
            Some(error) = write_failed.recv() => break lost(error),
            // The writer finished something: the top of the loop looks
            // again.
            () = written.notified(), if waiting => {}
        }
        if !pump(&mut transfer, &mut held, &jobs, link) {
            break CloseReason::ClosedLocally;
        }
    };
    // What became of the login is known now, and not only once the port is
    // closed: a job that closed the session does not wait for long (#622).
    drop(login);
    // A transfer cut short by the session's end: the device is told, and
    // a file half received goes.
    if transfer.is_none() {
        transfer = starting.take();
    }
    if let Some(running) = &mut transfer {
        running.cut_short(&reason);
        let _ = pump(&mut transfer, &mut held, &jobs, link);
    }

    // Closing from this side lets typed input still queued go out first;
    // otherwise the port is gone already. Either way the session reports
    // closed only once the port is closed, so it can be opened again.
    drop(jobs);
    drop(output);
    if reason != CloseReason::ClosedLocally {
        stop.store(true, Ordering::Relaxed);
    }
    if tokio::time::timeout(CLOSE_FLUSH, finished.recv())
        .await
        .is_err()
    {
        stop.store(true, Ordering::Relaxed);
        let _ = tokio::time::timeout(CLOSE_FLUSH, finished.recv()).await;
    }
    reason
}

/// After each step of a transfer: sends what it has to say, reports how
/// it stands, and once it has ended gives the line back to the terminal
/// (what the device sent after it, then the input held meanwhile).
/// Returns `false` if nobody is listening any more.
fn pump(
    transfer: &mut Option<Box<Transfer>>,
    held: &mut Vec<Job>,
    jobs: &Writer,
    link: &mut Link,
) -> bool {
    let Some(running) = transfer else {
        return true;
    };
    let output = running.take_output();
    if !output.is_empty() {
        let _ = jobs.send(Job::Write(super::Input::free(output)));
    }
    if let Some(status) = running.take_status() {
        link.report(SessionEvent::Transfer(status));
    }
    if !running.ended() {
        return true;
    }
    let leftover = running.take_leftover();
    *transfer = None;
    for job in held.drain(..) {
        let _ = jobs.send(job);
    }
    leftover.is_empty() || link.output(leftover)
}

/// The queue of the writer thread, and how many of its jobs are not done.
struct Writer {
    jobs: std_mpsc::Sender<Job>,
    pending: Arc<AtomicUsize>,
}

impl Writer {
    fn send(&self, job: Job) -> Result<(), std_mpsc::SendError<Job>> {
        self.pending.fetch_add(1, Ordering::SeqCst);
        self.jobs.send(job).inspect_err(|_| {
            self.pending.fetch_sub(1, Ordering::SeqCst);
        })
    }

    /// Whether all that was queued is written.
    fn idle(&self) -> bool {
        self.pending.load(Ordering::SeqCst) == 0
    }
}

async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Why a port could not be opened, with a hint for the usual causes.
fn open_failure(error: &io::Error) -> String {
    let hint = match error.kind() {
        // Windows says "access denied" for a port another program holds,
        // which the crate reports as no device.
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => {
            " (is the adapter plugged in, and the port not in use by another program?)"
        }
        _ => "",
    };
    format!("{error}{hint}")
}

/// The reader thread: reads the port whenever flow control has room and
/// passes what came on (counted in `flow` at once, so the window is exact),
/// until the session stops listening or the port fails.
fn read_port(
    mut line: Box<dyn SerialLine>,
    flow: &Flow,
    output: &mpsc::UnboundedSender<io::Result<Vec<u8>>>,
) {
    let mut buffer = vec![0; READ_SIZE];
    loop {
        let room = wait_on_thread(
            async {
                tokio::select! {
                    () = flow.room_to_read() => true,
                    () = output.closed() => false,
                }
            },
            SERIAL_POLL,
        );
        let result = match room {
            Some(false) => return,
            // While paused, still notice an unplugged adapter.
            None => line.check().map(|()| 0),
            Some(true) => line.read(&mut buffer),
        };
        match result {
            Ok(0) => {}
            Ok(count) => {
                flow.read(count);
                if output.send(Ok(buffer[..count].to_vec())).is_err() {
                    return;
                }
            }
            Err(error) => {
                let _ = output.send(Err(error));
                return;
            }
        }
    }
}

/// Waits on this (non-runtime) thread for `future`, at most `limit`:
/// `None` if it was not ready by then. Needs no runtime: what it waits on
/// (flow control, a channel closing) wakes the thread itself.
pub(super) fn wait_on_thread<T>(future: impl Future<Output = T>, limit: Duration) -> Option<T> {
    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    let deadline = Instant::now() + limit;
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return Some(value);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        thread::park_timeout(left);
    }
}

/// The writer thread: writes typed input and sends breaks in order, until
/// the queue closes or `stop` is set; reports a failing port on `failed`.
fn write_port(
    mut line: Box<dyn SerialLine>,
    queued: &std_mpsc::Receiver<Job>,
    failed: &mpsc::UnboundedSender<io::Error>,
    stop: &AtomicBool,
    (pending, written): &(Arc<AtomicUsize>, Arc<Notify>),
) {
    while let Ok(job) = queued.recv() {
        let done = match job {
            // Wiped once written: it may be a login answer (#131).
            Job::Write(mut input) => {
                let done = write_all(line.as_mut(), &input.bytes, stop);
                zeroize::Zeroize::zeroize(&mut input.bytes);
                done
            }
            Job::Break => send_break(line.as_mut()),
        };
        pending.fetch_sub(1, Ordering::SeqCst);
        written.notify_one();
        if let Err(error) = done {
            let _ = failed.send(error);
            return;
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
    }
}

fn write_all(line: &mut dyn SerialLine, mut bytes: &[u8], stop: &AtomicBool) -> io::Result<()> {
    while !bytes.is_empty() && !stop.load(Ordering::Relaxed) {
        let written = line.write(bytes)?;
        bytes = &bytes[written..];
    }
    Ok(())
}

fn send_break(line: &mut dyn SerialLine) -> io::Result<()> {
    line.set_break(true)?;
    thread::sleep(BREAK_DURATION);
    line.set_break(false)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    use super::must_be_a_terminal;

    #[test]
    fn a_file_that_opened_is_refused_for_not_being_a_terminal() {
        let file = tempfile::tempfile().unwrap();
        let error = must_be_a_terminal(file.as_raw_fd(), "/dev/ttyX").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("not a terminal"), "{error}");
    }

    #[test]
    fn a_pseudo_terminal_is_a_terminal() {
        let (mut device, mut line) = (-1, -1);
        // SAFETY: openpty writes two descriptors into the integers given.
        let done = unsafe {
            libc::openpty(
                &mut device,
                &mut line,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        assert_eq!(done, 0);
        // SAFETY: both were just opened and are owned here.
        let (_device, line) = unsafe { (OwnedFd::from_raw_fd(device), OwnedFd::from_raw_fd(line)) };
        must_be_a_terminal(line.as_raw_fd(), "/dev/pts/0").unwrap();
    }
}
