//! The telnet BINARY option (RFC 856) for a file transfer (#136): agreed
//! both ways before a transfer starts and given up again once it ended, so
//! that Enter goes out as a network virtual terminal's end of line before
//! and after it.
//!
//! Each direction is negotiated by itself, by RFC 1143's rules: only an
//! answer the session waits for changes a direction, and asking for one
//! again before the device answered the last request waits for that answer
//! first. A direction counts as binary exactly where it is in the byte
//! stream: what the device sends stays binary until its `WONT BINARY` has
//! come, what the session sends until it said so itself.

use super::{DO, DONT, IAC, WILL, WONT};

pub(super) const BINARY: u8 = 0;

/// Where one direction stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Direction {
    #[default]
    Off,
    /// The session asked and waits for the answer; `undo`: it wants it no
    /// more, and says so once it is agreed.
    Asked {
        undo: bool,
    },
    On,
    /// The session ended it and waits for the device's word; `again`: it
    /// wants it again since, and asks once that has come.
    Ending {
        again: bool,
    },
    /// The device refused it, or ended it, since the session last asked.
    Refused,
}

impl Direction {
    /// Asks for it: `request` (`WILL` or `DO`).
    fn ask(&mut self, request: u8, out: &mut Vec<u8>) {
        *self = match *self {
            Self::Off | Self::Refused => {
                out.extend_from_slice(&[IAC, request, BINARY]);
                Self::Asked { undo: false }
            }
            Self::Asked { .. } => Self::Asked { undo: false },
            Self::On => Self::On,
            Self::Ending { .. } => Self::Ending { again: true },
        };
    }

    /// Ends it: `refusal` (`WONT` or `DONT`).
    fn end(&mut self, refusal: u8, out: &mut Vec<u8>) {
        *self = match *self {
            Self::Off | Self::Refused => Self::Off,
            Self::Asked { .. } => Self::Asked { undo: true },
            Self::On => {
                out.extend_from_slice(&[IAC, refusal, BINARY]);
                Self::Ending { again: false }
            }
            Self::Ending { .. } => Self::Ending { again: false },
        };
    }

    /// The device agrees or offers. `false`: the session did not ask, so it
    /// is refused as any option it does not take.
    fn agreed(&mut self, refusal: u8, out: &mut Vec<u8>) -> bool {
        *self = match *self {
            Self::Off | Self::Refused => return false,
            Self::Asked { undo: false } | Self::On | Self::Ending { again: true } => Self::On,
            Self::Asked { undo: true } => {
                out.extend_from_slice(&[IAC, refusal, BINARY]);
                Self::Ending { again: false }
            }
            // Agreed where the session ended it: the device has it wrong.
            Self::Ending { again: false } => Self::Off,
        };
        true
    }

    /// The device refuses, or ends it.
    fn refused(&mut self, request: u8, refusal: u8, out: &mut Vec<u8>) {
        *self = match *self {
            Self::Off => Self::Off,
            Self::Refused | Self::Asked { undo: false } => Self::Refused,
            Self::Asked { undo: true } | Self::Ending { again: false } => Self::Off,
            Self::On => {
                out.extend_from_slice(&[IAC, refusal, BINARY]);
                Self::Refused
            }
            Self::Ending { again: true } => {
                out.extend_from_slice(&[IAC, request, BINARY]);
                Self::Asked { undo: false }
            }
        };
    }
}

/// Whether a file's bytes pass unchanged both ways.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Carries {
    Unchanged,
    /// The device has not answered yet.
    Asked,
    /// Not in at least one direction.
    Refused,
}

/// The option in both directions.
#[derive(Debug, Default)]
pub(super) struct Binary {
    /// What the session sends (`WILL`, answered by `DO`).
    sending: Direction,
    /// What the device sends (`DO`, answered by `WILL`).
    receiving: Direction,
}

impl Binary {
    /// Asks for both directions: what to send.
    pub(super) fn ask(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        self.sending.ask(WILL, &mut out);
        self.receiving.ask(DO, &mut out);
        out
    }

    /// Ends both: what to send. Whatever the session sends after it is a
    /// network virtual terminal's again.
    pub(super) fn end(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        self.sending.end(WONT, &mut out);
        self.receiving.end(DONT, &mut out);
        out
    }

    /// Takes the device's `verb` about BINARY, its answer into `replies`.
    /// `false`: an offer or request the session did not ask for.
    pub(super) fn negotiate(&mut self, verb: u8, replies: &mut Vec<u8>) -> bool {
        match verb {
            DO => return self.sending.agreed(WONT, replies),
            WILL => return self.receiving.agreed(DONT, replies),
            DONT => self.sending.refused(WILL, WONT, replies),
            _ => self.receiving.refused(DO, DONT, replies),
        }
        true
    }

    /// Whether what the session sends now is binary.
    pub(super) fn sends(&self) -> bool {
        self.sending == Direction::On
    }

    /// Whether what the device sends now is binary.
    pub(super) fn receives(&self) -> bool {
        matches!(self.receiving, Direction::On | Direction::Ending { .. })
    }

    pub(super) fn carries(&self) -> Carries {
        match (self.sending, self.receiving) {
            (Direction::On, Direction::On) => Carries::Unchanged,
            (Direction::Refused, _) | (_, Direction::Refused) => Carries::Refused,
            _ => Carries::Asked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(binary: &mut Binary, verb: u8) -> (bool, Vec<u8>) {
        let mut replies = Vec::new();
        let taken = binary.negotiate(verb, &mut replies);
        (taken, replies)
    }

    #[test]
    fn a_request_nobody_made_is_left_to_be_refused() {
        let mut binary = Binary::default();
        assert_eq!(told(&mut binary, DO), (false, vec![]));
        assert_eq!(told(&mut binary, WILL), (false, vec![]));
        assert_eq!(told(&mut binary, DONT), (true, vec![]));
        assert!(!binary.sends() && !binary.receives());
    }

    #[test]
    fn each_direction_ends_where_it_does_in_the_stream() {
        let mut binary = Binary::default();
        assert_eq!(binary.ask(), [IAC, WILL, BINARY, IAC, DO, BINARY]);
        assert_eq!(told(&mut binary, DO), (true, vec![]));
        assert_eq!(binary.carries(), Carries::Asked);
        assert_eq!(told(&mut binary, WILL), (true, vec![]));
        assert_eq!(binary.carries(), Carries::Unchanged);

        assert_eq!(binary.end(), [IAC, WONT, BINARY, IAC, DONT, BINARY]);
        assert!(!binary.sends(), "what follows WONT is not binary");
        assert!(binary.receives(), "the device has not said so yet");
        assert_eq!(told(&mut binary, DONT), (true, vec![]));
        assert_eq!(told(&mut binary, WONT), (true, vec![]));
        assert!(!binary.receives());
    }

    /// The answers to the last end are not taken for a refusal of the next
    /// request.
    #[test]
    fn asking_again_at_once_waits_for_the_last_answers() {
        let mut binary = Binary::default();
        binary.ask();
        told(&mut binary, DO);
        told(&mut binary, WILL);
        binary.end();
        assert_eq!(binary.ask(), Vec::<u8>::new());
        assert_eq!(binary.carries(), Carries::Asked);
        assert_eq!(told(&mut binary, DONT), (true, vec![IAC, WILL, BINARY]));
        assert_eq!(told(&mut binary, WONT), (true, vec![IAC, DO, BINARY]));
        told(&mut binary, DO);
        told(&mut binary, WILL);
        assert_eq!(binary.carries(), Carries::Unchanged);
    }

    #[test]
    fn an_agreement_that_comes_too_late_is_undone() {
        let mut binary = Binary::default();
        binary.ask();
        assert_eq!(binary.end(), Vec::<u8>::new());
        assert_eq!(told(&mut binary, DO), (true, vec![IAC, WONT, BINARY]));
        assert_eq!(told(&mut binary, WILL), (true, vec![IAC, DONT, BINARY]));
        assert_eq!(told(&mut binary, DONT), (true, vec![]));
        assert_eq!(told(&mut binary, WONT), (true, vec![]));
        assert!(!binary.sends() && !binary.receives());
    }

    #[test]
    fn a_device_that_ends_it_is_answered_once_and_can_be_asked_again() {
        let mut binary = Binary::default();
        binary.ask();
        told(&mut binary, DO);
        told(&mut binary, WILL);
        assert_eq!(told(&mut binary, DONT), (true, vec![IAC, WONT, BINARY]));
        assert_eq!(told(&mut binary, DONT), (true, vec![]));
        assert_eq!(binary.carries(), Carries::Refused);
        assert_eq!(binary.end(), [IAC, DONT, BINARY]);
        assert_eq!(told(&mut binary, WONT), (true, vec![]));
        assert_eq!(binary.ask(), [IAC, WILL, BINARY, IAC, DO, BINARY]);
    }
}
