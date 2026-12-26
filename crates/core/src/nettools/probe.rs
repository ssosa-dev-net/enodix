//! Ping and traceroute from this computer, without administrator rights.
//!
//! What each system lets a program do:
//!
//! - Windows: both, through its ICMP functions (`probe/windows.rs`).
//! - Linux: a ping needs the system's leave (`net.ipv4.ping_group_range`,
//!   which most distributions give everyone); where it is not given, a ping
//!   ends saying so and how to give it. Traceroute uses the same leave, and
//!   without it sends UDP, as the `traceroute` command does, which needs
//!   none (`probe/linux.rs`).
//! - Elsewhere: neither yet, and they say so.
//!
//! [`Probes::start`] runs one on a thread of its own and tells it all as
//! [`ProbeEvent`]s, the last of them [`ProbeEvent::Finished`], once.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
#[path = "probe/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "probe/windows.rs"]
mod system;
#[cfg(not(any(windows, target_os = "linux")))]
#[path = "probe/other.rs"]
mod system;

/// The most pings of a run that is not until stopped.
pub const MAX_COUNT: u32 = 1000;
/// From one ping's start to the next one's, once the first is answered or
/// given up.
const PING_EVERY: Duration = Duration::from_secs(1);
/// How long a ping's answer is waited for.
const PING_TIMEOUT: Duration = Duration::from_secs(2);
/// How far a traceroute goes, and how often each distance is tried.
const MAX_HOPS: u8 = 30;
const TRIES: u8 = 3;
/// How long each try's answer is waited for.
const HOP_TIMEOUT: Duration = Duration::from_secs(1);
/// Longer than any name of the DNS.
const MAX_TARGET: usize = 255;

/// What a packet carries: the letters that Windows' own ping sends, so that
/// it tells nobody on the way which program it is from.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
const DATA: [u8; 32] = *b"abcdefghijklmnopqrstuvwabcdefghi";

const NO_ROUTE: &str = "no route to that network";
const NO_HOST: &str = "that address cannot be reached";
const REFUSED: &str = "refused there, probably by a firewall";
const FORBIDDEN: &str = "not allowed there (a firewall or an access list)";
const NO_WAY_FROM_HERE: &str = "this computer found no way to that address";

/// One run of [`Probes`].
pub type ProbeId = u64;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeRequest {
    /// An address or a name.
    pub target: String,
    pub family: Family,
    #[serde(flatten)]
    pub probe: Probe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Probe {
    /// `count` times, or until stopped.
    Ping {
        count: Option<u32>,
    },
    Trace,
}

/// Which of a name's addresses to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Family {
    /// The one the system puts first.
    Any,
    V4,
    V6,
}

/// What came back for one packet.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Answer {
    /// The target answered. `ttl`: what was left of the answer's own, where
    /// the system says it.
    Reply {
        from: String,
        millis: f64,
        ttl: Option<u8>,
    },
    /// The packet's hops ran out at this router on the way.
    Passed { from: String, millis: f64 },
    /// It could not go on. `from`: who said so; `None`: this computer.
    Refused { from: Option<String>, what: String },
    /// Nothing, in the time given.
    Silent,
}

/// The pings so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    pub sent: u32,
    pub received: u32,
    /// Of those sent, in percent: 100 only when none came back, 0 only when
    /// all did.
    pub lost_percent: u32,
    /// Of the answers, in milliseconds; `None` before the first.
    pub min: Option<f64>,
    pub average: Option<f64>,
    pub max: Option<f64>,
}

impl Tally {
    fn add(&mut self, answer: &Answer) {
        self.sent += 1;
        if let Answer::Reply { millis, .. } = *answer {
            let total = self.average.unwrap_or(0.0) * f64::from(self.received) + millis;
            self.received += 1;
            self.average = Some(total / f64::from(self.received));
            self.min = Some(self.min.map_or(millis, |min| min.min(millis)));
            self.max = Some(self.max.map_or(millis, |max| max.max(millis)));
        }
        let lost = u64::from(self.sent - self.received);
        let percent = (lost * 100 + u64::from(self.sent) / 2) / u64::from(self.sent);
        self.lost_percent = match (lost, self.received) {
            (0, _) => 0,
            (_, 0) => 100,
            _ => percent.clamp(1, 99) as u32,
        };
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProbeEvent {
    /// The target's address is known, and the first packet goes out.
    /// `note`: what is different about this run, if anything.
    Started {
        address: String,
        note: Option<String>,
    },
    /// One ping, numbered from 1.
    Ping {
        number: u32,
        answer: Answer,
        tally: Tally,
    },
    /// One of a hop's tries, both numbered from 1.
    Hop {
        hop: u8,
        attempt: u8,
        answer: Answer,
    },
    /// It is over; nothing follows. `failed`: it could not be done at all.
    /// `summary`: how it ended, in a sentence.
    Finished { failed: bool, summary: String },
}

/// The pings and traceroutes that run.
#[derive(Clone, Default)]
pub struct Probes {
    running: Arc<Mutex<Running>>,
}

#[derive(Default)]
struct Running {
    last: ProbeId,
    runs: HashMap<ProbeId, Arc<Run>>,
}

impl Probes {
    /// Starts `request`, and tells what happens to `on_event`, never two
    /// events at once. It answers whether anybody still listens: `false`
    /// ends the run. It must not call back into this [`Probes`].
    pub fn start(
        &self,
        request: ProbeRequest,
        on_event: impl FnMut(ProbeEvent) -> bool + Send + 'static,
    ) -> Result<ProbeId, String> {
        let target = checked(&request)?;
        let run = Arc::new(Run {
            listener: Mutex::new(Some(Box::new(on_event))),
        });
        let id = {
            let mut running = lock(&self.running);
            running.last += 1;
            let id = running.last;
            running.runs.insert(id, run.clone());
            id
        };
        let runs = self.running.clone();
        let spawned = std::thread::Builder::new()
            .name("network probe".into())
            .spawn(move || {
                let (failed, summary) = match go(&run, &target, &request) {
                    Ok(summary) => (false, summary),
                    Err(reason) => (true, reason),
                };
                run.finish(failed, summary);
                lock(&runs).runs.remove(&id);
            });
        if let Err(error) = spawned {
            lock(&self.running).runs.remove(&id);
            return Err(format!("the system gave no thread for it: {error}"));
        }
        Ok(id)
    }

    /// Stops the run `id`: its last event is told before this returns, and
    /// nothing more is sent. Nothing if it is over.
    pub fn stop(&self, id: ProbeId) {
        let run = lock(&self.running).runs.remove(&id);
        if let Some(run) = run {
            run.finish(false, "Stopped.".into());
        }
    }

    /// Stops every run.
    pub fn stop_all(&self) {
        let runs = std::mem::take(&mut lock(&self.running).runs);
        for run in runs.into_values() {
            run.finish(false, "Stopped.".into());
        }
    }

    /// How many run.
    pub fn count(&self) -> usize {
        lock(&self.running).runs.len()
    }
}

type Listener = Box<dyn FnMut(ProbeEvent) -> bool + Send>;

struct Run {
    /// `None` once it is over.
    listener: Mutex<Option<Listener>>,
}

impl Run {
    /// Tells `event`; `false` if the run is over.
    fn tell(&self, event: ProbeEvent) -> bool {
        let mut listener = lock(&self.listener);
        let heard = listener.as_mut().is_some_and(|tell| tell(event));
        if !heard {
            *listener = None;
        }
        heard
    }

    fn finish(&self, failed: bool, summary: String) {
        if let Some(mut tell) = lock(&self.listener).take() {
            tell(ProbeEvent::Finished { failed, summary });
        }
    }

    fn over(&self) -> bool {
        lock(&self.listener).is_none()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The target as it is looked up, or why it is none.
fn checked(request: &ProbeRequest) -> Result<String, String> {
    if let Probe::Ping { count: Some(count) } = request.probe {
        if !(1..=MAX_COUNT).contains(&count) {
            return Err(format!(
                "Ping between 1 and {MAX_COUNT} times, or until stopped."
            ));
        }
    }
    let target = request.target.trim();
    let bare = target
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(target);
    if bare.is_empty() {
        return Err("Type an address or a name first.".into());
    }
    if bare.len() > MAX_TARGET || bare.contains(|c: char| c.is_whitespace() || "/\\@".contains(c)) {
        return Err("That is not one address or name.".into());
    }
    Ok(bare.to_owned())
}

fn resolve(target: &str, family: Family) -> Result<SocketAddr, String> {
    let found: Vec<SocketAddr> = (target, 0)
        .to_socket_addrs()
        .map_err(|error| {
            format!("The name {target} was not found, or could not be looked up ({error}).")
        })?
        .collect();
    let wanted = found.into_iter().find(|address| match family {
        Family::Any => true,
        Family::V4 => address.is_ipv4(),
        Family::V6 => address.is_ipv6(),
    });
    wanted.ok_or_else(|| match family {
        Family::Any => format!("The name {target} was not found."),
        Family::V4 => format!("{target} has no IPv4 address."),
        Family::V6 => format!("{target} has no IPv6 address."),
    })
}

/// An address as the user writes it: with its interface if it has one, and
/// no port.
fn written(address: &SocketAddr) -> String {
    match address {
        SocketAddr::V6(v6) if v6.scope_id() != 0 => format!("{}%{}", v6.ip(), v6.scope_id()),
        other => other.ip().to_string(),
    }
}

/// Runs `request`; how it ended.
fn go(run: &Run, target: &str, request: &ProbeRequest) -> Result<String, String> {
    let address = resolve(target, request.family)?;
    if run.over() {
        return Ok(String::new());
    }
    let trace = request.probe == Probe::Trace;
    let mut prober = system::Prober::new(address, trace)?;
    let shown = written(&address);
    if !run.tell(ProbeEvent::Started {
        address: shown.clone(),
        note: prober.note(),
    }) {
        return Ok(String::new());
    }
    match request.probe {
        Probe::Ping { count } => Ok(ping(run, &mut prober, count, &shown)),
        Probe::Trace => trace_route(run, &mut prober, &shown),
    }
}

/// A packet's answer. An error of the system's own (no way to that network
/// just now) counts as an answer of this computer's.
fn ask(prober: &mut system::Prober, hops: Option<u8>, timeout: Duration) -> Answer {
    prober
        .ask(hops, timeout)
        .unwrap_or_else(|error| Answer::Refused {
            from: None,
            what: refusal(&error),
        })
}

fn refusal(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NetworkUnreachable | io::ErrorKind::AddrNotAvailable => {
            "this computer has no way to that network".into()
        }
        io::ErrorKind::HostUnreachable => NO_WAY_FROM_HERE.into(),
        // EACCES, where a firewall's refusal is EPERM.
        io::ErrorKind::PermissionDenied if error.raw_os_error() == Some(13) => {
            "it is a broadcast address, or a route of this computer forbids it".into()
        }
        io::ErrorKind::PermissionDenied => "this computer's firewall does not let it out".into(),
        _ => format!("this computer could not send it: {error}"),
    }
}

fn ping(run: &Run, prober: &mut system::Prober, count: Option<u32>, shown: &str) -> String {
    let mut tally = Tally::default();
    let mut refused = None;
    for number in 1..=count.unwrap_or(u32::MAX) {
        let sent = Instant::now();
        let answer = ask(prober, None, PING_TIMEOUT);
        tally.add(&answer);
        if let Answer::Refused { from, what } = &answer {
            refused = Some(match from {
                Some(from) => format!("{from} says: {what}"),
                None => what.clone(),
            });
        }
        if !run.tell(ProbeEvent::Ping {
            number,
            answer,
            tally,
        }) {
            break;
        }
        if count != Some(number) {
            std::thread::sleep(PING_EVERY.saturating_sub(sent.elapsed()));
            if run.over() {
                break;
            }
        }
    }
    match (tally.received, tally.sent) {
        (0, _) if refused.is_some() => {
            format!("No answer from {shown}: {}.", refused.unwrap_or_default())
        }
        (0, _) => format!(
            "No answer from {shown}. That alone does not mean it is down: many devices and \
             firewalls drop pings."
        ),
        (received, sent) if received == sent => format!("{shown} answered every ping."),
        (received, sent) => format!("{shown} answered {received} of {sent} pings."),
    }
}

fn trace_route(run: &Run, prober: &mut system::Prober, shown: &str) -> Result<String, String> {
    let mut last_heard = 0;
    for hop in 1..=MAX_HOPS {
        let mut reached = false;
        let mut refused = None;
        for attempt in 1..=TRIES {
            if run.over() {
                return Ok(String::new());
            }
            let answer = ask(prober, Some(hop), HOP_TIMEOUT);
            match &answer {
                Answer::Reply { .. } => reached = true,
                Answer::Refused { from: None, what } => {
                    return Err(format!("Not sent: {what}."));
                }
                Answer::Refused {
                    from: Some(from),
                    what,
                } => refused = Some(format!("{from} says: {what}")),
                Answer::Passed { .. } | Answer::Silent => {}
            }
            if !matches!(answer, Answer::Silent) {
                last_heard = hop;
            }
            if !run.tell(ProbeEvent::Hop {
                hop,
                attempt,
                answer,
            }) {
                return Ok(String::new());
            }
        }
        if reached {
            let hops = if hop == 1 { "hop" } else { "hops" };
            return Ok(format!("Reached {shown} in {hop} {hops}."));
        }
        if let Some(refused) = refused {
            return Ok(format!("The way ends at hop {hop}: {refused}."));
        }
    }
    Ok(match last_heard {
        0 => format!(
            "Nothing on the way to {shown} answered. That alone does not mean it is down: \
             firewalls often drop these packets."
        ),
        hop => format!(
            "{shown} did not answer within {MAX_HOPS} hops; the last answer came from hop {hop}. \
             That alone does not mean it is down: firewalls often drop these packets."
        ),
    })
}

/// What `from` answered instead of the target. This computer reports its own
/// failures in the same way (nobody on the local network has the address),
/// and is no device on the way.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn refused(from: SocketAddr, what: String) -> Answer {
    if !is_here(from) {
        return Answer::Refused {
            from: Some(written(&from)),
            what,
        };
    }
    Answer::Refused {
        from: None,
        what: if what == NO_ROUTE || what == NO_HOST {
            NO_WAY_FROM_HERE.into()
        } else if what == REFUSED || what == FORBIDDEN {
            "this computer does not let it out, probably its firewall".into()
        } else {
            what
        },
    }
}

/// Whether `address` is this computer's own: what it would send there from
/// is then the same address. Nothing is sent.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn is_here(mut address: SocketAddr) -> bool {
    if address.ip().is_unspecified() {
        return true;
    }
    let any: IpAddr = if address.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    address.set_port(9);
    UdpSocket::bind((any, 0))
        .and_then(|socket| {
            socket.connect(address)?;
            socket.local_addr()
        })
        .is_ok_and(|from| from.ip() == address.ip())
}

/// What an ICMP error of `kind` and `code` about a packet to `target` says.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn unreachable(target: IpAddr, kind: u8, code: u8) -> String {
    match (target.is_ipv4(), kind, code) {
        (true, 3, 0) | (false, 1, 0) => NO_ROUTE,
        (true, 3, 1) | (false, 1, 3) => NO_HOST,
        // About a port, but a ping has none, and a UDP packet that reached
        // the target counts as an answer.
        (true, 3, 3) | (false, 1, 4) => REFUSED,
        (true, 3, 9 | 10 | 13) | (false, 1, 1 | 5) => FORBIDDEN,
        _ => "it cannot be delivered",
    }
    .into()
}
