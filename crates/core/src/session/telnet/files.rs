//! File transfers over a telnet or raw TCP session (#136): the same engine
//! as on a serial line ([`Transfer`]), its bytes carried unchanged. On
//! telnet that takes the BINARY option both ways ([`super::binary`]): a
//! device that does not agree gets no transfer, as it may drop the eighth
//! bit or turn CR LF into one Enter. A raw TCP port changes nothing.
//!
//! While a transfer runs or waits to start, the device's data is its,
//! what the user types and a break wait (in order), and the login watch
//! and the anti-idle text say nothing. Telnet's own commands go on: the
//! probes of a quiet link, NOP, the window size. They are no data, so the
//! device keeps them out of the file.

use std::collections::VecDeque;
use std::time::Instant;

use super::binary::Carries;
use super::{Out, Telnet, ToDevice};
use crate::session::modem::{cancel_sequence, OfferWatch, Transfer};
use crate::session::{CloseReason, Command, Link, SessionEvent, TransferDirection, TransferError};

/// The transfer of one session, if any, and what waits for its end.
#[derive(Default)]
pub(super) struct Files {
    running: Option<Box<Transfer>>,
    /// Asked for, until what was typed before it is on its way and the
    /// device agreed to BINARY.
    starting: Option<Starting>,
    /// What the user typed (and breaks) meanwhile.
    held: Vec<Command>,
    /// The same once the transfer ended, for [`Files::released`].
    released: VecDeque<Command>,
    /// A device's `sz` or `rz` starting, offered to the user.
    offers: OfferWatch,
}

struct Starting {
    transfer: Box<Transfer>,
    /// When the device must have answered about BINARY, once it was asked.
    answer_by: Option<Instant>,
}

const NO_TELNET: &str = "this port does not speak telnet, so the file could not pass unchanged: \
     open the console server's port as a raw TCP session instead";
const REFUSED: &str = "the device refused telnet's BINARY option, so the file could not pass \
     unchanged: use the console server's raw TCP port, or SSH, if it has one";
const NO_ANSWER: &str = "the device did not answer about telnet's BINARY option, so the file \
     could not be sure to pass unchanged: use the console server's raw TCP port, or SSH, if it \
     has one";
const TURNED_OFF: &str = "the device turned telnet's BINARY option off, so the rest could not \
     pass unchanged";

impl Files {
    /// Whether a transfer runs or waits to start.
    pub(super) fn busy(&self) -> bool {
        self.running.is_some() || self.starting.is_some()
    }

    /// Whether the device may be read now. While a transfer runs, only once
    /// it read all it was given and what it said is written, so that a
    /// device that never takes what it asks for cannot make the session
    /// hold more and more.
    pub(super) fn may_read(&self, to_device: &ToDevice) -> bool {
        self.running
            .as_ref()
            .is_none_or(|running| running.wants_input() && to_device.idle())
    }

    /// When [`Files::tick`] is due.
    pub(super) fn due(&self) -> Option<Instant> {
        [
            self.running.as_ref().map(|running| running.deadline()),
            self.starting
                .as_ref()
                .and_then(|starting| starting.answer_by),
            self.offers.deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub(super) fn tick(&mut self, link: &mut Link) {
        let now = Instant::now();
        if let Some(running) = &mut self.running {
            running.tick(now);
        }
        self.offers.tick(now);
        if self.offers.take_closed() {
            link.report(SessionEvent::ZmodemOfferClosed);
        }
    }

    /// Before each wait of the session: starts the transfer once it may,
    /// sends what it has to say and reports how it stands. Returns what the
    /// device sent after the transfer ended, for the terminal.
    pub(super) fn step(
        &mut self,
        telnet: &mut Telnet,
        to_device: &ToDevice,
        link: &mut Link,
    ) -> Vec<u8> {
        let now = Instant::now();
        let carries = telnet.carries_files();
        if let Some(Starting {
            mut transfer,
            mut answer_by,
        }) = self.starting.take()
        {
            let idle = to_device.idle();
            match carries {
                Carries::Unchanged if idle => transfer.start(now),
                Carries::Unchanged => answer_by = None,
                Carries::Refused => transfer.give_up(REFUSED),
                // The request is out: the wait for the answer begins.
                Carries::Asked if idle && answer_by.is_none() => {
                    answer_by = Some(now + transfer.reply_wait());
                }
                Carries::Asked if answer_by.is_some_and(|by| now >= by) => {
                    transfer.give_up(NO_ANSWER);
                }
                Carries::Asked => {}
            }
            if transfer.ended() || (idle && carries == Carries::Unchanged) {
                self.running = Some(transfer);
            } else {
                self.starting = Some(Starting {
                    transfer,
                    answer_by,
                });
            }
        } else if let Some(running) = &mut self.running {
            if !running.ended() && carries != Carries::Unchanged {
                running.give_up(TURNED_OFF);
            }
            if to_device.idle() {
                running.read_on(now);
            }
        }
        self.pump(telnet, to_device, link)
    }

    /// Sends what the transfer has to say and reports it; once it has
    /// ended, ends BINARY and gives the session back to the terminal.
    fn pump(&mut self, telnet: &mut Telnet, to_device: &ToDevice, link: &mut Link) -> Vec<u8> {
        let Some(running) = &mut self.running else {
            return Vec::new();
        };
        let output = running.take_output();
        if !output.is_empty() {
            let _ = to_device.send(Out::own(telnet.carry(output)));
        }
        if let Some(status) = running.take_status() {
            link.report(SessionEvent::Transfer(status));
        }
        if !running.ended() {
            return Vec::new();
        }
        let leftover = running.take_leftover();
        self.running = None;
        let end = telnet.end_binary();
        if !end.is_empty() {
            let _ = to_device.send(Out::own(end));
        }
        self.released.extend(self.held.drain(..));
        leftover
    }

    /// What the device sent: the transfer's if one runs, else given back
    /// for the terminal.
    pub(super) fn received(&mut self, data: Vec<u8>) -> Vec<u8> {
        let Some(running) = &mut self.running else {
            return data;
        };
        running.received(&data, Instant::now());
        Vec::new()
    }

    /// Whether a `sz` or `rz` starts in `data`, on its way to the terminal.
    pub(super) fn offer(&mut self, data: &[u8]) -> Option<TransferDirection> {
        if self.busy() {
            return None;
        }
        self.offers.output(data, Instant::now())
    }

    /// Offers it to the user, once the terminal has that data.
    pub(super) fn tell(&mut self, offer: Option<TransferDirection>, link: &mut Link) {
        if self.offers.take_closed() {
            link.report(SessionEvent::ZmodemOfferClosed);
        }
        if let Some(direction) = offer {
            link.report(SessionEvent::ZmodemOffer(direction));
        }
    }

    /// Typed input or a break: waits for the transfer's end.
    pub(super) fn hold(&mut self, command: Command) {
        self.held.push(command);
    }

    /// The next command held during the last transfer, before any other.
    pub(super) fn released(&mut self) -> Option<Command> {
        if self.busy() {
            return None;
        }
        self.released.pop_front()
    }

    /// Takes a command about transfers.
    pub(super) fn command(
        &mut self,
        command: Command,
        telnet: &mut Telnet,
        to_device: &ToDevice,
        link: &mut Link,
    ) {
        match command {
            Command::Transfer { transfer, reply } => {
                if self.busy() {
                    let _ = reply.send(Err(TransferError::Running));
                    return;
                }
                self.offers.started();
                let _ = reply.send(Ok(()));
                self.begin(transfer, telnet, to_device, link);
            }
            Command::CancelTransfer => {
                if let Some(Starting { mut transfer, .. }) = self.starting.take() {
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
            Command::RefuseZmodem if !self.busy() && self.offers.refused(Instant::now()) => {
                let _ = to_device.send(Out::own(telnet.carry(cancel_sequence())));
            }
            _ => {}
        }
    }

    fn begin(
        &mut self,
        mut transfer: Box<Transfer>,
        telnet: &mut Telnet,
        to_device: &ToDevice,
        link: &mut Link,
    ) {
        // Shown as waiting while the device is asked about BINARY.
        if let Some(status) = transfer.take_status() {
            link.report(SessionEvent::Transfer(status));
        }
        // What was held for the last transfer and is not sent yet waits for
        // this one too.
        self.held.extend(self.released.drain(..));
        if !telnet.takes_options() {
            transfer.give_up(NO_TELNET);
            self.running = Some(transfer);
            return;
        }
        let ask = telnet.ask_binary();
        if !ask.is_empty() {
            let _ = to_device.send(Out::own(ask));
        }
        self.starting = Some(Starting {
            transfer,
            answer_by: None,
        });
    }

    /// The session ended for `reason`: so does the transfer. A file half
    /// received goes (or is kept to resume), and the window hears why.
    pub(super) fn end(
        &mut self,
        reason: &CloseReason,
        telnet: &mut Telnet,
        to_device: &ToDevice,
        link: &mut Link,
    ) {
        let starting = self.starting.take().map(|starting| starting.transfer);
        let Some(mut transfer) = self.running.take().or(starting) else {
            return;
        };
        transfer.cut_short(reason);
        self.running = Some(transfer);
        let leftover = self.pump(telnet, to_device, link);
        if !leftover.is_empty() {
            link.output(leftover);
        }
    }
}
