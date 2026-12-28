//! What a file transfer needs of the session that carries it, in one place
//! for every kind of session (#508): serial, SSH, telnet and raw TCP.
//!
//! [`Driver`] owns the transfer running, the one about to start, what the
//! user types meanwhile and the offers of a device's `sz` or `rz`, and it
//! keeps these rules:
//!
//! - A transfer starts only once everything typed before it is written, and
//!   the line carries it unchanged ([`Line`]).
//! - What the user types and a break wait from the moment the transfer is
//!   asked for until it has ended and the device's program is over, then go
//!   out in order, before anything typed later. The program does not say
//!   when it is over, and what comes before that is lost (`rz` reads it with
//!   the last bytes of the transfer, or throws it away as it gives the
//!   terminal back): the device has shown text, its prompt, and then
//!   nothing for [`PROMPT_QUIET`], or [`PROGRAM_END`] has passed. A session
//!   that ends meanwhile sends none of it.
//! - The transfer gets more of what the device sent only once it read all it
//!   had and everything it said is written, so a device that never takes what
//!   it asks for cannot make the session hold more and more.
//! - Nothing of a transfer reaches the terminal, and what the device sends
//!   after it does.
//!
//! The session calls [`Driver::step`] before each of its waits, saying
//! whether all it was given to write is written, and sends what the step
//! returns. **While [`Driver::busy`], one of its waits must end each time a
//! write finishes**, also one that finished between the step and the wait:
//! what the step decided stands until the next step, so without that wakeup
//! the transfer would stand still until its timeout (#382).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::zmodem::OfferWatch;
use super::{cancel_sequence, Transfer, TransferDirection, TransferError};
use crate::session::{CloseReason, Command, Link, SessionEvent};

/// What is kept of the device's data while the transfer cannot read it, on a
/// session that cannot stop reading the device ([`Driver::received`]): more
/// than that ends the transfer (#135).
const PARKED_MOST: usize = 256 * 1024;

/// How long the device must be quiet, once it showed text after a
/// transfer, to be back at its prompt.
const PROMPT_QUIET: Duration = Duration::from_millis(250);

/// The longest wait for that: a device may show nothing after a transfer, or
/// never stop.
const PROGRAM_END: Duration = Duration::from_secs(3);

/// Whether the line carries a file unchanged now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::session) enum Line {
    Ready,
    /// Not known yet: a transfer waits to start.
    NotYet,
    /// No, for this reason: the transfer fails with it.
    Unfit(&'static str),
}

/// What a step leaves the session to do.
#[derive(Debug, Default)]
pub(in crate::session) struct Step {
    /// To send to the device, before anything typed later.
    pub(in crate::session) to_device: Vec<u8>,
    /// What the device sent after the transfer ended, for the terminal.
    pub(in crate::session) to_terminal: Vec<u8>,
    /// Whether a transfer ended in this step.
    pub(in crate::session) ended: bool,
}

/// The time after a transfer in which the device's program may still run.
#[derive(Debug, Clone, Copy)]
struct Ending {
    /// When it counts as over, whatever the device shows.
    latest: Instant,
    /// When the device last sent something, once it showed text.
    shown: Option<Instant>,
}

impl Ending {
    /// The device sent `data` at `now`. The line end behind its last header
    /// and the bytes of a cancel are the program's, not text.
    fn sent(&mut self, data: &[u8], now: Instant) {
        if self.shown.is_some() || data.iter().any(u8::is_ascii_graphic) {
            self.shown = Some(now);
        }
    }

    fn over(self) -> Instant {
        self.shown
            .map_or(self.latest, |shown| self.latest.min(shown + PROMPT_QUIET))
    }
}

/// The file transfers of one session.
#[derive(Default)]
pub(in crate::session) struct Driver {
    running: Option<Box<Transfer>>,
    /// Asked for, until what was typed before it is written and the line is
    /// ready. Never beside a running one.
    starting: Option<Box<Transfer>>,
    /// After one ended, until the device's program is over too.
    ending: Option<Ending>,
    /// What the user typed (and breaks) since the transfer was asked for,
    /// until [`Driver::command`] gives it back after the end.
    held: VecDeque<Command>,
    offers: OfferWatch,
    /// The session's own bytes for the device: the cancel of a refused offer.
    own: Vec<u8>,
    /// Whether everything was written at the last step, which gave nothing
    /// more to write.
    written: bool,
    /// What the device sent before the transfer could read it.
    parked: VecDeque<Vec<u8>>,
    parked_bytes: usize,
}

impl Driver {
    /// Whether a transfer runs, waits to start or has only just ended: typed
    /// input and breaks go to [`Driver::hold`].
    pub(in crate::session) fn busy(&self) -> bool {
        self.transferring() || self.ending.is_some()
    }

    fn transferring(&self) -> bool {
        self.running.is_some() || self.starting.is_some()
    }

    /// Whether the session's own text (a login answer, anti-idle) must stay
    /// out of the line: a transfer has it, or what was typed during one is
    /// still to go out.
    pub(in crate::session) fn has_the_line(&self) -> bool {
        self.busy() || !self.held.is_empty()
    }

    /// The transfer that waits to start, if any.
    pub(in crate::session) fn starting(&self) -> Option<&Transfer> {
        self.starting.as_deref()
    }

    /// Whether the device may be read now, as of the last step.
    pub(in crate::session) fn may_read(&self) -> bool {
        self.running
            .as_ref()
            .is_none_or(|running| self.written && self.parked.is_empty() && running.wants_input())
    }

    /// When [`Driver::tick`] is due.
    pub(in crate::session) fn due(&self) -> Option<Instant> {
        let running = self.running.as_ref().map(|running| {
            let deadline = running.deadline();
            running
                .status_due()
                .map_or(deadline, |due| deadline.min(due))
        });
        let over = self.ending.map(Ending::over);
        running
            .into_iter()
            .chain(self.offers.deadline())
            .chain(over)
            .min()
    }

    pub(in crate::session) fn tick(&mut self, link: &mut Link) {
        let now = Instant::now();
        if let Some(running) = &mut self.running {
            running.tick(now);
        }
        if self.ending.is_some_and(|ending| now >= ending.over()) {
            self.ending = None;
        }
        self.offers.tick(now);
        self.tell(None, link);
    }

    /// Before each wait of the session: starts the transfer once it may,
    /// lets it read on and reports how it stands. `written`: all the session
    /// was given to write is written.
    pub(in crate::session) fn step(&mut self, written: bool, line: Line, link: &mut Link) -> Step {
        let now = Instant::now();
        let mut step = Step {
            to_device: std::mem::take(&mut self.own),
            ..Step::default()
        };
        let written = written && step.to_device.is_empty();
        if let Some(mut transfer) = self.starting.take() {
            match line {
                Line::Unfit(reason) => transfer.give_up(reason),
                Line::Ready if written => transfer.start(now),
                Line::Ready | Line::NotYet => {
                    self.starting = Some(transfer);
                    return step;
                }
            }
            self.running = Some(transfer);
        }
        let Some(running) = &mut self.running else {
            return step;
        };
        if let Line::Unfit(reason) = line {
            running.give_up(reason);
        }
        if written {
            running.read_on(now);
        }
        loop {
            step.to_device.extend(running.take_output());
            if let Some(status) = running.take_status(now) {
                link.report(SessionEvent::Transfer(status));
            }
            let reads_on =
                written && step.to_device.is_empty() && running.wants_input() && !running.ended();
            if !reads_on {
                break;
            }
            let Some(bytes) = self.parked.pop_front() else {
                break;
            };
            self.parked_bytes -= bytes.len();
            running.received(&bytes, now);
        }
        self.written = written && step.to_device.is_empty();
        if running.ended() {
            step.ended = true;
            step.to_terminal = running.take_leftover();
            step.to_terminal.extend(self.parked.drain(..).flatten());
            self.parked_bytes = 0;
            self.running = None;
            let mut ending = Ending {
                latest: now + PROGRAM_END,
                shown: None,
            };
            ending.sent(&step.to_terminal, now);
            self.ending = Some(ending);
        }
        step
    }

    /// What the device sent: the transfer's if one runs, else given back for
    /// the terminal. A session that can leave the device unread does so
    /// unless [`Driver::may_read`]; what another reads too early waits here,
    /// and a device that sends far more than it takes fails the transfer.
    pub(in crate::session) fn received(&mut self, data: Vec<u8>) -> Vec<u8> {
        let may_read = self.may_read();
        let Some(running) = &mut self.running else {
            if let Some(ending) = &mut self.ending {
                ending.sent(&data, Instant::now());
            }
            return data;
        };
        if data.is_empty() {
            // Nothing to keep: an SSH device may send empty messages forever.
            return data;
        }
        if may_read {
            running.received(&data, Instant::now());
        } else {
            self.parked_bytes += data.len();
            self.parked.push_back(data);
            if self.parked_bytes > PARKED_MOST {
                running.give_up(
                    "the device sent far more than it took in: \
                     it may not be running a file transfer",
                );
            }
        }
        Vec::new()
    }

    /// Whether a `sz` or `rz` starts in `data`, on its way to the terminal.
    pub(in crate::session) fn offer(&mut self, data: &[u8]) -> Option<TransferDirection> {
        if self.transferring() {
            return None;
        }
        self.offers.output(data, Instant::now())
    }

    /// Offers it to the user, once the terminal has that data, and says so if
    /// the offer before closed by itself.
    pub(in crate::session) fn tell(&mut self, offer: Option<TransferDirection>, link: &mut Link) {
        if self.offers.take_closed() {
            link.report(SessionEvent::ZmodemOfferClosed);
        }
        if let Some(direction) = offer {
            link.report(SessionEvent::ZmodemOffer(direction));
        }
    }

    /// The session's next command: what was held during the last transfer
    /// goes before any other. Input withdrawn meanwhile is dropped.
    pub(in crate::session) async fn command(&mut self, link: &mut Link) -> Command {
        loop {
            let held = if self.busy() {
                None
            } else {
                self.held.pop_front()
            };
            let command = match held {
                Some(held) => held,
                None => link.command().await,
            };
            if !matches!(&command, Command::Write(input) if input.is_withdrawn()) {
                return command;
            }
        }
    }

    /// Typed input or a break while [`Driver::busy`] (or a transfer asked for
    /// behind them): waits for the end.
    pub(in crate::session) fn hold(&mut self, command: Command) {
        self.held.push_back(command);
    }

    /// Takes a command about transfers. Returns whether a transfer was taken
    /// on: it writes to the device from now on.
    pub(in crate::session) fn take(&mut self, command: Command, link: &mut Link) -> bool {
        match command {
            Command::Transfer {
                mut transfer,
                reply,
            } => {
                if self.transferring() {
                    let _ = reply.send(Err(TransferError::Running));
                    return false;
                }
                if self.ending.is_some() && !self.held.is_empty() {
                    // After what was typed before it.
                    self.hold(Command::Transfer { transfer, reply });
                    return false;
                }
                self.ending = None;
                self.offers.started();
                let _ = reply.send(Ok(()));
                // Shown as waiting until it starts.
                if let Some(status) = transfer.take_status(Instant::now()) {
                    link.report(SessionEvent::Transfer(status));
                }
                self.starting = Some(transfer);
                return true;
            }
            Command::CancelTransfer => {
                if let Some(mut transfer) = self.starting.take() {
                    // Never started: ended here (the device is told, as it
                    // may be waiting).
                    transfer.cancel();
                    self.running = Some(transfer);
                } else if let Some(running) = &mut self.running {
                    running.cancel();
                }
            }
            Command::AnswerTransfer { question, yes } => {
                if let Some(running) = &mut self.running {
                    running.answer(question, yes, Instant::now());
                }
            }
            Command::RefuseZmodem
                if !self.transferring() && self.offers.refused(Instant::now()) =>
            {
                self.own.extend(cancel_sequence());
            }
            _ => {}
        }
        false
    }

    /// The session ended for `reason`: so does the transfer. A file half
    /// received goes (or is kept to resume), the window hears why, and what
    /// was held is never typed. The step returned has what tells the device,
    /// if it is still there.
    pub(in crate::session) fn end(&mut self, reason: &CloseReason, link: &mut Link) -> Step {
        self.held.clear();
        if let Some(transfer) = self.starting.take() {
            self.running = Some(transfer);
        }
        if let Some(running) = &mut self.running {
            running.cut_short(reason);
        }
        self.step(false, Line::Ready, link)
    }
}
