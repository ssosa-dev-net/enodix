//! A device's data connection to the FTP server (#137): the second
//! connection each file or listing goes over. Passive, the server opens a
//! port for one connection from the device's own address; active, it
//! connects to the device's own address, never to another host (the FTP
//! bounce attack) nor to a port below 1024. The whole of it lives in the
//! task of the device's connection: dropped, its port or socket is closed.

use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::Ordering;

use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::time::Instant;

use super::super::door::about_a_connection;
use super::super::{bind_exclusive, canonical};
use super::{FtpOperation, FtpOutcome, PassivePorts, Shared};

/// The lowest port of the device an active connection goes to.
const LOWEST_ACTIVE_PORT: u16 = 1024;

/// Connections waiting at a passive port: only one is ever taken.
const PASSIVE_BACKLOG: i32 = 4;

/// The two ends of a device's connection, which its data connections keep
/// to: an IPv4 address written as IPv6 as plain IPv4.
#[derive(Clone, Copy)]
pub(super) struct Ends {
    /// The server's address the device connected to.
    pub(super) local: SocketAddr,
    pub(super) device: SocketAddr,
}

impl Ends {
    pub(super) fn new(local: SocketAddr, device: SocketAddr) -> Self {
        // An IPv6 address keeps the interface it goes with (`fe80::1%4`).
        let plain = |address: SocketAddr| match canonical(address.ip()) {
            IpAddr::V4(v4) => SocketAddr::new(v4.into(), address.port()),
            IpAddr::V6(_) => address,
        };
        Self {
            local: plain(local),
            device: plain(device),
        }
    }
}

/// What the next transfer goes over.
#[derive(Default)]
pub(super) enum Data {
    /// Nothing: the device has not said.
    #[default]
    None,
    /// A passive port, waiting for the device until `until`.
    Listening {
        listener: TcpListener,
        port: u16,
        until: Instant,
    },
    /// The device connected to it; its port is closed again.
    Connected { socket: TcpStream, until: Instant },
    /// The device waits on this port of its own.
    Active { port: u16 },
}

impl Data {
    /// Opens a passive port on the address the device is connected to.
    pub(super) fn listen(shared: &Shared, ends: &Ends) -> std::io::Result<(Self, u16)> {
        let PassivePorts { first, last } = shared.passive_ports;
        let count = u32::from(last.saturating_sub(first)) + 1;
        // Any of them, so that the next one is not known beforehand.
        let mut random = [0u8; 4];
        let _ = getrandom::fill(&mut random);
        let start = u32::from_le_bytes(random) % count;
        let mut failed = None;
        for step in 0..count {
            let port = first + ((start + step) % count) as u16;
            let mut address = ends.local;
            address.set_port(port);
            let bound = bind_exclusive(address, socket2::Type::STREAM, &shared.allowed).and_then(
                |socket| {
                    socket.listen(PASSIVE_BACKLOG)?;
                    TcpListener::from_std(socket.into())
                },
            );
            match bound {
                Ok(listener) => {
                    let port = listener.local_addr()?.port();
                    let until = Instant::now() + shared.data_wait;
                    let data = Self::Listening {
                        listener,
                        port,
                        until,
                    };
                    return Ok((data, port));
                }
                Err(error) => failed = Some(error),
            }
        }
        Err(failed.unwrap_or_else(|| std::io::ErrorKind::AddrInUse.into()))
    }

    /// Waits while a passive port waits: until the device connected, or
    /// not in time. A connection from any other address is closed at once.
    /// Safe to cancel.
    async fn settle(&mut self, shared: &Shared, ends: &Ends) {
        while let Self::Listening {
            listener,
            port,
            until,
        } = self
        {
            let (port, until) = (*port, *until);
            tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok((socket, from)) if canonical(from.ip()) == ends.device.ip() => {
                        *self = Self::Connected { socket, until };
                    }
                    Ok((socket, from)) => {
                        drop(socket);
                        shared.strangers.fetch_add(1, Ordering::Relaxed);
                        let reason = format!(
                            "a data connection from another address than the device's ({})",
                            ends.device.ip()
                        );
                        if let Some(reason) = shared.door.refuse("stranger", reason) {
                            let what = format!("port {port}");
                            let outcome = FtpOutcome::Refused { reason };
                            shared.log.add(from, FtpOperation::Connect, &what, outcome);
                        }
                    }
                    Err(error) if about_a_connection(&error) => {}
                    Err(_) => *self = Self::None,
                },
                _ = tokio::time::sleep_until(until) => {
                    *self = Self::None;
                    shared.log.add(
                        ends.device,
                        FtpOperation::Other,
                        &format!("port {port}"),
                        FtpOutcome::Refused {
                            reason: format!(
                                "the device made no data connection to it within {} seconds (a firewall may block it): closed",
                                shared.data_wait.as_secs()
                            ),
                        },
                    );
                }
            }
        }
    }

    /// Takes the device's connection to a passive port as it comes, and
    /// closes what is not used in time, for as long as it is polled. Safe
    /// to cancel.
    pub(super) async fn keep(&mut self, shared: &Shared, ends: &Ends) -> Infallible {
        loop {
            self.settle(shared, ends).await;
            match self {
                Self::Connected { until, .. } => {
                    let until = *until;
                    tokio::time::sleep_until(until).await;
                    *self = Self::None;
                }
                _ => std::future::pending::<()>().await,
            }
        }
    }

    /// The connection for the transfer asked for now; why not, in words.
    pub(super) async fn open(&mut self, shared: &Shared, ends: &Ends) -> Result<TcpStream, String> {
        self.settle(shared, ends).await;
        match std::mem::take(self) {
            Self::Connected { socket, .. } => Ok(socket),
            Self::Active { port } => connect(shared, ends, port).await,
            Self::Listening { .. } | Self::None => Err("the device made no data connection".into()),
        }
    }
}

/// Connects to `port` of the device, from the address it is connected to.
async fn connect(shared: &Shared, ends: &Ends, port: u16) -> Result<TcpStream, String> {
    let (mut from, mut to) = (ends.local, ends.device);
    from.set_port(0);
    to.set_port(port);
    let connecting = async {
        let socket = if to.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        socket.bind(from)?;
        socket.connect(to).await
    };
    match tokio::time::timeout(shared.data_wait, connecting).await {
        Ok(Ok(socket)) => Ok(socket),
        Ok(Err(error)) => Err(format!(
            "port {port} of the device cannot be connected to: {error}"
        )),
        Err(_) => Err(format!("port {port} of the device does not answer")),
    }
}

/// Why a device's `PORT` or `EPRT` is refused: the reply's code and text.
pub(super) type Refused = (u16, &'static str);

const NOT_AN_ADDRESS: Refused = (501, "not an address and a port");

/// The port of an address the device gave, if it is its own and a port
/// the server connects to.
pub(super) fn active_port(ends: &Ends, address: IpAddr, port: u16) -> Result<u16, Refused> {
    if canonical(address) != ends.device.ip() {
        return Err((
            504,
            "data connections go only to the address the device is connected from",
        ));
    }
    if port < LOWEST_ACTIVE_PORT {
        return Err((504, "data connections go only to a port above 1023"));
    }
    Ok(port)
}

/// `PORT`'s address and port: `192,0,2,1,195,80`.
pub(super) fn parse_port(text: &str) -> Result<(IpAddr, u16), Refused> {
    let mut numbers = [0u8; 6];
    let mut parts = text.trim().split(',');
    for number in &mut numbers {
        let part = parts.next().ok_or(NOT_AN_ADDRESS)?;
        *number = digits(part)
            .and_then(|part| part.parse().ok())
            .ok_or(NOT_AN_ADDRESS)?;
    }
    if parts.next().is_some() {
        return Err(NOT_AN_ADDRESS);
    }
    let [a, b, c, d, high, low] = numbers;
    Ok((
        Ipv4Addr::new(a, b, c, d).into(),
        u16::from_be_bytes([high, low]),
    ))
}

/// `EPRT`'s address and port (RFC 2428): `|1|192.0.2.1|50000|`,
/// `|2|2001:db8::1|50000|`, with any delimiter.
pub(super) fn parse_eprt(text: &str) -> Result<(IpAddr, u16), Refused> {
    let text = text.trim();
    let delimiter = text
        .chars()
        .next()
        .filter(|c| c.is_ascii_graphic() && !c.is_ascii_alphanumeric())
        .ok_or(NOT_AN_ADDRESS)?;
    let parts: Vec<&str> = text.split(delimiter).collect();
    let ["", protocol, address, port, ""] = parts[..] else {
        return Err(NOT_AN_ADDRESS);
    };
    let address: IpAddr = match protocol {
        "1" => address.parse::<Ipv4Addr>().map(IpAddr::from).ok(),
        "2" => address.parse::<std::net::Ipv6Addr>().map(IpAddr::from).ok(),
        _ => return Err((522, "network protocol not supported, use (1,2)")),
    }
    .ok_or(NOT_AN_ADDRESS)?;
    let port = digits(port)
        .and_then(|port| port.parse().ok())
        .ok_or(NOT_AN_ADDRESS)?;
    Ok((address, port))
}

/// `text` if it is digits only (`parse` would take a `+`).
fn digits(text: &str) -> Option<&str> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn a_port_command_is_six_numbers() {
        assert_eq!(parse_port("192,0,2,1,195,80"), Ok((ip("192.0.2.1"), 50000)));
        for wrong in [
            "",
            "192,0,2,1,195",
            "192,0,2,1,195,80,1",
            "192,0,2,1,195,256",
            "192,0,2,1,+1,80",
            "192.0.2.1,195,80",
            "a,0,2,1,195,80",
        ] {
            assert_eq!(parse_port(wrong), Err(NOT_AN_ADDRESS), "{wrong}");
        }
    }

    #[test]
    fn an_eprt_command_names_its_protocol() {
        assert_eq!(
            parse_eprt("|1|192.0.2.1|50000|"),
            Ok((ip("192.0.2.1"), 50000))
        );
        assert_eq!(
            parse_eprt("!2!2001:db8::1!50000!"),
            Ok((ip("2001:db8::1"), 50000))
        );
        assert_eq!(parse_eprt("|3|x|50000|").unwrap_err().0, 522);
        for wrong in [
            "",
            "|1|2001:db8::1|50000|",
            "|2|192.0.2.1|50000|",
            "|1|192.0.2.1|50000",
            "|1|192.0.2.1|70000|",
            "|1|192.0.2.1|+5000|",
            "1192.0.2.1",
        ] {
            assert_eq!(parse_eprt(wrong), Err(NOT_AN_ADDRESS), "{wrong}");
        }
    }

    #[test]
    fn an_active_connection_goes_only_to_an_unprivileged_port_of_the_device() {
        let ends = Ends::new(
            "[::ffff:192.0.2.10]:21".parse().unwrap(),
            "[::ffff:192.0.2.1]:40000".parse().unwrap(),
        );
        assert_eq!(active_port(&ends, ip("192.0.2.1"), 50000), Ok(50000));
        assert_eq!(active_port(&ends, ip("::ffff:192.0.2.1"), 1024), Ok(1024));
        assert_eq!(
            active_port(&ends, ip("192.0.2.2"), 50000).unwrap_err().0,
            504
        );
        assert_eq!(
            active_port(&ends, ip("192.0.2.10"), 50000).unwrap_err().0,
            504
        );
        for port in [0, 22, 25, 1023] {
            assert_eq!(
                active_port(&ends, ip("192.0.2.1"), port).unwrap_err().0,
                504
            );
        }
    }
}
