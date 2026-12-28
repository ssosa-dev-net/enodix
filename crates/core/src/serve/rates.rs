//! How fast requests (TFTP) or connections (SFTP) may come to a server
//! (#137): so many per address in a window, so many a second in all; more
//! are dropped unanswered.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// How many addresses the counts keep; past this the oldest are let go,
/// and while all are recent new addresses are dropped.
const MAX_TRACKED_ADDRESSES: usize = 4096;

/// Counts what comes, for the limits on how fast it may.
pub(crate) struct Rates {
    per_address: HashMap<IpAddr, (Instant, u32)>,
    second: (Instant, u32),
    most_per_address: u32,
    window: Duration,
    most_per_second: u32,
}

/// What to do with what came, as its rate goes.
#[derive(PartialEq)]
pub(crate) enum Rate {
    Take,
    /// Dropped; the first dropped of its address in a window is logged.
    Drop {
        first: bool,
    },
}

impl Rates {
    /// At most `most_per_address` from one address in `window`, and
    /// `most_per_second` a second from all: what an address sends past its
    /// own limit takes nothing of the others' share.
    pub(crate) fn new(most_per_address: u32, window: Duration, most_per_second: u32) -> Self {
        Self {
            per_address: HashMap::new(),
            second: (Instant::now(), 0),
            most_per_address,
            window,
            most_per_second,
        }
    }

    pub(crate) fn count(&mut self, address: IpAddr) -> Rate {
        let now = Instant::now();
        if now.duration_since(self.second.0) >= Duration::from_secs(1) {
            self.second = (now, 0);
        }
        if !self.per_address.contains_key(&address)
            && self.per_address.len() >= MAX_TRACKED_ADDRESSES
        {
            let window = self.window;
            self.per_address
                .retain(|_, (start, _)| now.duration_since(*start) < window);
            if self.per_address.len() >= MAX_TRACKED_ADDRESSES {
                return Rate::Drop { first: false };
            }
        }
        let entry = self.per_address.entry(address).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        entry.1 = entry.1.saturating_add(1);
        if entry.1 > self.most_per_address {
            return Rate::Drop {
                first: entry.1 == self.most_per_address + 1,
            };
        }
        self.second.1 += 1;
        if self.second.1 > self.most_per_second {
            return Rate::Drop { first: false };
        }
        Rate::Take
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_over_its_own_limit_uses_nothing_of_the_others_share() {
        let mut rates = Rates::new(20, Duration::from_secs(60), 50);
        let (busy, other) = (IpAddr::from([192, 0, 2, 1]), IpAddr::from([192, 0, 2, 2]));
        for _ in 0..1000 {
            rates.count(busy);
        }
        assert!(rates.count(other) == Rate::Take);
    }
}
