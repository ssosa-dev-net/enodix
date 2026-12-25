//! The file transfer programs of the test devices' shells (#136): what a
//! device behind a console server runs when `copy xmodem:` or `sz` is typed.
//! Each is a modem peer ([`super::modem`], [`super::zmodem`]) on a thread of
//! its own, at the far end of a local socket the test server relays the
//! session's bytes to.
//!
//! | line                | effect                                            |
//! |---------------------|---------------------------------------------------|
//! | `rx`, `rb`          | receives one file with XMODEM, a batch with YMODEM |
//! | `sx <bytes>`        | sends [`awkward`] bytes with XMODEM-1K            |
//! | `sb <bytes>`        | sends two files of them with YMODEM               |
//! | `rx-cut`, `sx-cut <bytes>` | the same, and the device cuts the connection after two blocks |
//! | `rx-cancel`         | the same, and the device cancels it after two blocks |
//! | `rx-slow`           | listens for a second before it asks for the file  |
//! | `rx-pause`          | as `rx`, but after three blocks it only listens for a second |
//! | `sx-endless`, `sb-endless` | sends a file that never ends, of no stated size |
//! | `rx-refuse`         | takes a block that came damaged for one to ask again for |
//! | `sz [<name> [<bytes>]]`, `rz`, `rzflood <pairs>` | ZMODEM; the last a hostile `rz` |

use std::io;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::modem::{Faults, ModemDevice, Role, Seen};
use super::zmodem::{ZFaults, ZRole, ZSeen, ZmodemDevice};

/// `length` bytes that a line which is not clean changes: every byte value,
/// after the pairs telnet and terminals take for something else (`IAC`
/// alone, doubled and before a command, CR before LF, NUL and another CR,
/// XON and XOFF, Ctrl+C, Ctrl+D, a run of CANs). Never ends in XMODEM's
/// padding.
pub fn awkward(length: usize) -> Vec<u8> {
    const PAIRS: &[u8] = &[
        0xFF, 0xFF, 0xFF, 0xF3, 0xFF, 0xFB, 0x00, 0xFF, 0x0D, 0x0A, 0x0D, 0x00, 0x0D, 0x0D, 0x0A,
        0x11, 0x13, 0x03, 0x04, 0x18, 0x18, 0x18, 0x0D, 0xFF, 0xFF, 0x0D, 0x0A, 0x00, 0x7F, 0x08,
    ];
    let mut bytes: Vec<u8> = PAIRS
        .iter()
        .copied()
        .chain(0..=255)
        .cycle()
        .take(length)
        .collect();
    if let Some(last) = bytes.last_mut() {
        *last = 0x55;
    }
    bytes
}

/// What the programs of one server saw, in the order they ended.
#[derive(Default)]
pub struct Record {
    modem: Mutex<Vec<Seen>>,
    zmodem: Mutex<Vec<ZSeen>>,
}

impl Record {
    /// The XMODEM and YMODEM programs that ended.
    pub fn modem(&self) -> Vec<Seen> {
        self.modem.lock().unwrap().clone()
    }

    /// The ZMODEM programs that ended.
    pub fn zmodem(&self) -> Vec<ZSeen> {
        self.zmodem.lock().unwrap().clone()
    }
}

enum Peer {
    Modem(Box<(Role, Faults)>),
    Zmodem(ZRole),
}

/// A program as typed.
pub struct Program {
    peer: Peer,
    /// The device cuts the connection once the program ended.
    pub cuts: bool,
}

impl Program {
    /// The program `line` runs, if it is one of them.
    pub fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_whitespace();
        let name = words.next()?;
        let words: Vec<&str> = words.collect();
        let bytes = |at: usize, or: usize| {
            words
                .get(at)
                .and_then(|word| word.parse().ok())
                .unwrap_or(or)
        };
        let after_two = Faults {
            silent_after: Some(2),
            ..Faults::default()
        };
        let cancelling = Faults {
            cancel_after: Some(2),
            ..Faults::default()
        };
        let endless = Faults {
            endless: true,
            no_size: true,
            ..Faults::default()
        };
        let modem = |role, faults| Peer::Modem(Box::new((role, faults)));
        let peer = match name {
            "rx" => modem(Role::ReceiveXmodem, Faults::default()),
            "rx-slow" => modem(
                Role::ReceiveXmodem,
                Faults {
                    listen_first: Some(Duration::from_secs(1)),
                    ..Faults::default()
                },
            ),
            "rx-pause" => modem(
                Role::ReceiveXmodem,
                Faults {
                    listen_after: Some((3, Duration::from_secs(1))),
                    ..Faults::default()
                },
            ),
            "rx-cut" => modem(Role::ReceiveXmodem, after_two),
            "rx-cancel" => modem(Role::ReceiveXmodem, cancelling),
            "rx-refuse" => modem(
                Role::ReceiveXmodem,
                Faults {
                    refuse_damaged: true,
                    ..Faults::default()
                },
            ),
            "rb" => modem(Role::ReceiveYmodem, Faults::default()),
            "sx" | "sx-cut" => modem(
                Role::SendXmodem {
                    data: awkward(bytes(0, 3000)),
                    large: true,
                },
                if name == "sx" {
                    Faults::default()
                } else {
                    after_two
                },
            ),
            "sx-endless" => modem(
                Role::SendXmodem {
                    data: awkward(4096),
                    large: true,
                },
                endless,
            ),
            "sb-endless" => modem(
                Role::SendYmodem {
                    files: vec![
                        ("first.bin".into(), awkward(200)),
                        ("endless.bin".into(), awkward(4096)),
                    ],
                },
                endless,
            ),
            "sb" => modem(
                Role::SendYmodem {
                    files: vec![
                        ("first.bin".into(), awkward(bytes(0, 3000))),
                        ("second.bin".into(), awkward(200)),
                    ],
                },
                Faults::default(),
            ),
            "sz" => Peer::Zmodem(ZRole::Send(vec![(
                words.first().unwrap_or(&"notes.txt").to_string(),
                (0..bytes(1, 3000))
                    .map(|index| (index * 13 % 256) as u8)
                    .collect(),
            )])),
            "rz" => Peer::Zmodem(ZRole::Receive),
            "rzflood" => Peer::Zmodem(ZRole::Flood(bytes(0, 1000))),
            _ => return None,
        };
        Some(Self {
            peer,
            cuts: name.ends_with("-cut"),
        })
    }

    /// Runs it, its own line the socket returned: what is written there
    /// reaches it, what is read there is what it says, and the end comes
    /// once what it saw is in `record` (the prompt follows, and a test
    /// reads the record as soon as it has the prompt, #382).
    pub fn run(self, record: Arc<Record>) -> io::Result<Relayed> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let device_end = TcpStream::connect(listener.local_addr()?)?;
        let (shell_end, _) = listener.accept()?;
        let done = Arc::new(AtomicBool::new(false));
        let relayed = Relayed {
            line: shell_end,
            done,
        };
        // Both ends, until the program is over: a device goes on at the far
        // end of its console line when the session to it is gone.
        let held_open = (device_end.try_clone()?, relayed.line.try_clone()?);
        std::thread::spawn(move || {
            self.play(device_end, &record);
            drop(held_open);
        });
        Ok(relayed)
    }

    /// Runs it on `line` until it ends: what it saw is then in `record`.
    pub fn play(self, line: TcpStream, record: &Record) {
        match self.peer {
            Peer::Modem(modem) => {
                let (role, faults) = *modem;
                let seen = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    ModemDevice::play(line, role, faults)
                }));
                if let Ok(seen) = seen {
                    record.modem.lock().unwrap().push(seen);
                }
            }
            Peer::Zmodem(role) => {
                let device = ZmodemDevice::spawn(line, role, ZFaults::default());
                if let Ok(seen) = device.join() {
                    record.zmodem.lock().unwrap().push(seen);
                }
            }
        }
    }
}

/// The server's end of a running program's line.
pub struct Relayed {
    line: TcpStream,
    done: Arc<AtomicBool>,
}

impl Relayed {
    /// The line for reading what the program says, and what says it ended.
    pub fn reader(&self) -> io::Result<(tokio::net::TcpStream, Arc<AtomicBool>)> {
        let line = self.line.try_clone()?;
        line.set_nonblocking(true)?;
        Ok((tokio::net::TcpStream::from_std(line)?, self.done.clone()))
    }

    /// Whether the program ended: what comes now is the shell's.
    pub fn ended(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    /// Gives the program `bytes`; lost once it ended.
    pub fn write(&self, mut bytes: &[u8]) {
        use std::io::Write;
        // The socket does not block (its other handle is the runtime's). A
        // program that never reads loses what it does not take.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !bytes.is_empty() {
            match (&self.line).write(bytes) {
                Ok(count) => bytes = &bytes[count..],
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(_) => return,
            }
        }
    }
}
