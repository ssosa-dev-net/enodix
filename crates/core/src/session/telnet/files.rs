//! File transfers over a telnet or raw TCP session (#136), carried by the
//! [`Driver`] every kind of session has. What is telnet's own is here: the
//! bytes pass unchanged only with the BINARY option both ways
//! ([`super::binary`]), so a device that does not agree gets no transfer, as
//! it may drop the eighth bit or turn CR LF into one Enter. A raw TCP port
//! changes nothing.
//!
//! While a transfer has the line, telnet's own commands go on: the probes of
//! a quiet link, NOP, the window size. They are no data, so the device keeps
//! them out of the file.

use std::time::Instant;

use super::binary::Carries;
use super::{Out, Telnet, ToDevice};
use crate::session::modem::{Driver, Line, Step};
use crate::session::{CloseReason, Command, Link};

/// The transfers of one session, and BINARY for them.
#[derive(Default)]
pub(super) struct Files {
    pub(super) driver: Driver,
    /// When the device must have answered about BINARY, once it was asked for
    /// the transfer that waits to start.
    answer_by: Option<Instant>,
    /// When the last transfer ended.
    ended: Option<Instant>,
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
    /// When [`Files::step`] or [`Driver::tick`] is due.
    pub(super) fn due(&self) -> Option<Instant> {
        self.driver.due().into_iter().chain(self.answer_by).min()
    }

    /// Before each wait of the session ([`Driver::step`]). Returns what the
    /// device sent after the transfer ended, for the terminal.
    pub(super) fn step(
        &mut self,
        telnet: &mut Telnet,
        to_device: &ToDevice,
        link: &mut Link,
    ) -> Vec<u8> {
        let written = to_device.idle();
        let line = self.line(telnet, written);
        let step = self.driver.step(written, line, link);
        self.note_end(&step);
        send(step, telnet, to_device)
    }

    /// Whether the connection carries a file unchanged now. `written`: the
    /// device was sent all there was for it, a request for BINARY included.
    fn line(&mut self, telnet: &Telnet, written: bool) -> Line {
        let carries = telnet.carries_files();
        let Some(starting) = self.driver.starting() else {
            self.answer_by = None;
            return match carries {
                Carries::Unchanged => Line::Ready,
                Carries::Asked | Carries::Refused => Line::Unfit(TURNED_OFF),
            };
        };
        if !telnet.takes_options() {
            return Line::Unfit(NO_TELNET);
        }
        let now = Instant::now();
        match carries {
            Carries::Unchanged => {
                self.answer_by = None;
                Line::Ready
            }
            Carries::Refused => Line::Unfit(REFUSED),
            Carries::Asked if self.answer_by.is_some_and(|by| now >= by) => Line::Unfit(NO_ANSWER),
            Carries::Asked => {
                // The request is out: the wait for the answer begins.
                if written && self.answer_by.is_none() {
                    self.answer_by = Some(now + starting.reply_wait());
                }
                Line::NotYet
            }
        }
    }

    /// Takes a command about transfers ([`Driver::take`]); asks for BINARY
    /// for a transfer taken on, but not a port that speaks no telnet.
    pub(super) fn take(
        &mut self,
        command: Command,
        telnet: &mut Telnet,
        to_device: &ToDevice,
        link: &mut Link,
    ) -> bool {
        let taken = self.driver.take(command, link);
        if taken {
            // Each transfer has the whole wait, also one right after another
            // the device answered nothing for.
            self.answer_by = None;
        }
        if taken && telnet.takes_options() {
            let ask = telnet.ask_binary();
            if !ask.is_empty() {
                let _ = to_device.send(Out::own(ask));
            }
        }
        taken
    }

    /// The session ended for `reason`: so does the transfer ([`Driver::end`]).
    /// Whether there was one, which the device is told now, or one ended just
    /// before, so that what it was told may still be on its way.
    pub(super) fn end(
        &mut self,
        reason: &CloseReason,
        telnet: &mut Telnet,
        to_device: &ToDevice,
        link: &mut Link,
    ) -> bool {
        let step = self.driver.end(reason, link);
        self.note_end(&step);
        let leftover = send(step, telnet, to_device);
        if !leftover.is_empty() {
            link.output(leftover);
        }
        self.ended
            .is_some_and(|at| at.elapsed() < super::CLOSE_FLUSH)
    }

    fn note_end(&mut self, step: &Step) {
        if step.ended {
            self.ended = Some(Instant::now());
        }
    }
}

/// Sends what `step` has for the device and, once a transfer ended, ends
/// BINARY. Returns what is for the terminal.
fn send(step: Step, telnet: &mut Telnet, to_device: &ToDevice) -> Vec<u8> {
    if !step.to_device.is_empty() {
        let _ = to_device.send(Out::own(telnet.carry(step.to_device)));
    }
    if step.ended {
        let end = telnet.end_binary();
        if !end.is_empty() {
            let _ = to_device.send(Out::own(end));
        }
    }
    step.to_terminal
}
