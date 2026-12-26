//! Ping and traceroute on Linux, with sockets any program may open:
//!
//! - ICMP "ping sockets" (`SOCK_DGRAM` with `IPPROTO_ICMP`), if the group of
//!   the user is in `net.ipv4.ping_group_range`;
//! - else, for a traceroute, UDP to ports nothing listens on.
//!
//! What routers answer arrives in the socket's error queue (`IP_RECVERR`).

use std::io;
use std::mem::{size_of, zeroed};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use libc::{c_int, c_void};
use socket2::SockAddr;

use super::{unreachable, written, Answer};

const DATA: [u8; 32] = *b"enodix network tools ping packet";
/// The first of the ports `traceroute` sends to.
const FIRST_PORT: u16 = 33434;
const PORTS: u16 = 256;
/// An ICMP echo header: type, code, checksum, identifier, number.
const HEADER: usize = 8;

const NOT_ALLOWED: &str =
    "This Linux does not let programs ping without administrator rights. An administrator can \
     allow it for every user with: sudo sysctl -w net.ipv4.ping_group_range=\"0 2147483647\". \
     Traceroute works without it.";

pub(super) struct Prober {
    target: SocketAddr,
    socket: OwnedFd,
    udp: bool,
    /// The number of the last packet, which its answer names.
    number: u16,
}

/// An answer read from the socket.
struct Heard {
    from: SocketAddr,
    /// `None`: an echo reply. Else the error's type and code.
    error: Option<(u8, u8)>,
    ttl: Option<u8>,
}

impl Prober {
    pub(super) fn new(target: SocketAddr, trace: bool) -> Result<Self, String> {
        let (icmp, v6) = match target {
            SocketAddr::V4(_) => (libc::IPPROTO_ICMP, false),
            SocketAddr::V6(_) => (libc::IPPROTO_ICMPV6, true),
        };
        let (socket, udp) = match open(v6, icmp) {
            Ok(socket) => (socket, false),
            Err(error) if refused_by_right(&error) => {
                if !trace {
                    return Err(NOT_ALLOWED.into());
                }
                (open(v6, libc::IPPROTO_UDP).map_err(no_socket)?, true)
            }
            Err(error) => return Err(no_socket(error)),
        };
        let prober = Self {
            target,
            socket,
            udp,
            number: 0,
        };
        let options = if v6 {
            [
                (libc::IPPROTO_IPV6, libc::IPV6_RECVERR),
                (libc::IPPROTO_IPV6, libc::IPV6_RECVHOPLIMIT),
            ]
        } else {
            [
                (libc::IPPROTO_IP, libc::IP_RECVERR),
                (libc::IPPROTO_IP, libc::IP_RECVTTL),
            ]
        };
        for (level, option) in options {
            prober.set(level, option, 1).map_err(no_socket)?;
        }
        Ok(prober)
    }

    pub(super) fn note(&self) -> Option<String> {
        self.udp.then(|| {
            "Sent as UDP, as the traceroute command does: this Linux does not let programs send \
             pings without administrator rights."
                .into()
        })
    }

    pub(super) fn ask(&mut self, hops: Option<u8>, timeout: Duration) -> io::Result<Answer> {
        // An answer to the packet before that came too late.
        while self.read_error()?.is_some() || self.read_reply()?.is_some() {}
        self.number = self.number.wrapping_add(1);
        if let Some(hops) = hops {
            let (level, option) = match self.target {
                SocketAddr::V4(_) => (libc::IPPROTO_IP, libc::IP_TTL),
                SocketAddr::V6(_) => (libc::IPPROTO_IPV6, libc::IPV6_UNICAST_HOPS),
            };
            self.set(level, option, c_int::from(hops))?;
        }
        let started = Instant::now();
        if let Err(error) = self.send() {
            // It can be the error of an older packet, told late: once more.
            if self.read_error()?.is_none() {
                return Err(error);
            }
            self.send()?;
        }
        loop {
            let left = timeout.saturating_sub(started.elapsed());
            if left.is_zero() || !self.wait(left)? {
                return Ok(Answer::Silent);
            }
            let millis = started.elapsed().as_secs_f64() * 1000.0;
            // Both queues: either can hold a late answer to an older packet,
            // which is passed over.
            while let Some((number, heard)) = self.read_error()? {
                if number == Some(self.number) {
                    return Ok(self.answer(heard, millis));
                }
            }
            while let Some((number, heard)) = self.read_reply()? {
                if number == Some(self.number) {
                    return Ok(self.answer(heard, millis));
                }
            }
        }
    }

    fn answer(&self, heard: Heard, millis: f64) -> Answer {
        let from = written(&heard.from);
        let v6 = self.target.is_ipv6();
        match heard.error {
            None => Answer::Reply {
                from,
                millis,
                ttl: heard.ttl,
            },
            Some((11, _)) if !v6 => Answer::Passed { from, millis },
            Some((3, _)) if v6 => Answer::Passed { from, millis },
            // The target itself has nothing on the port the UDP went to:
            // the packet arrived.
            Some((kind, code))
                if self.udp
                    && (kind, code) == if v6 { (1, 4) } else { (3, 3) }
                    && heard.from.ip() == self.target.ip() =>
            {
                Answer::Reply {
                    from,
                    millis,
                    ttl: None,
                }
            }
            Some((kind, code)) => Answer::Refused {
                from: Some(from),
                what: unreachable(self.target.ip(), kind, code),
            },
        }
    }

    fn port(&self) -> u16 {
        FIRST_PORT + self.number % PORTS
    }

    fn send(&self) -> io::Result<()> {
        let mut target = self.target;
        let mut packet = Vec::with_capacity(HEADER + DATA.len());
        if self.udp {
            target.set_port(self.port());
        } else {
            // The kernel fills in the checksum and the identifier.
            let echo = if target.is_ipv4() { 8 } else { 128 };
            packet.extend([echo, 0, 0, 0, 0, 0]);
            packet.extend(self.number.to_be_bytes());
        }
        packet.extend(DATA);
        let address = SockAddr::from(target);
        // SAFETY: the packet and the address live through the call, with
        // their own sizes.
        let sent = unsafe {
            libc::sendto(
                self.socket.as_raw_fd(),
                packet.as_ptr().cast(),
                packet.len(),
                libc::MSG_NOSIGNAL,
                address.as_ptr().cast(),
                address.len(),
            )
        };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Whether something can be read within `time`.
    fn wait(&self, time: Duration) -> io::Result<bool> {
        let mut poll = libc::pollfd {
            fd: self.socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // Rounded up, so that the last part of a millisecond is no busy loop.
        let millis = c_int::try_from(time.as_millis() + 1).unwrap_or(c_int::MAX);
        // SAFETY: one `pollfd`, which lives through the call.
        match unsafe { libc::poll(&mut poll, 1, millis) } {
            0 => Ok(false),
            count if count > 0 => Ok(true),
            _ => match io::Error::last_os_error() {
                // A signal: the caller looks at the time and waits on.
                error if error.kind() == io::ErrorKind::Interrupted => Ok(true),
                error => Err(error),
            },
        }
    }

    /// The next error a router or the target sent, with the number of the
    /// packet it is about.
    fn read_error(&self) -> io::Result<Option<(Option<u16>, Heard)>> {
        let mut message = Message::new();
        let Some(length) = message.read(&self.socket, libc::MSG_ERRQUEUE)? else {
            return Ok(None);
        };
        let number = if self.udp {
            // The queue gives where the packet went, port and all.
            message.name().map(|went| {
                (0..PORTS)
                    .map(|back| self.number.wrapping_sub(back))
                    .find(|number| FIRST_PORT + number % PORTS == went.port())
            })
        } else {
            Some(number_in(&message.data[..length]))
        }
        .flatten();
        let mut heard = None;
        message.each_control(|level, kind, data| {
            let error = (level, kind) == (libc::IPPROTO_IP, libc::IP_RECVERR)
                || (level, kind) == (libc::IPPROTO_IPV6, libc::IPV6_RECVERR);
            if !error || data.len() < size_of::<libc::sock_extended_err>() {
                return;
            }
            // SAFETY: long enough, and read without asking for alignment.
            let what = unsafe {
                data.as_ptr()
                    .cast::<libc::sock_extended_err>()
                    .read_unaligned()
            };
            // Of the network, not of this computer (a packet too big, say).
            if !matches!(
                what.ee_origin,
                libc::SO_EE_ORIGIN_ICMP | libc::SO_EE_ORIGIN_ICMP6
            ) {
                return;
            }
            // Who sent it follows.
            if let Some(from) = address_in(&data[size_of::<libc::sock_extended_err>()..]) {
                heard = Some(Heard {
                    from,
                    error: Some((what.ee_type, what.ee_code)),
                    ttl: None,
                });
            }
        });
        // One of this computer's own is passed over: as one about no packet.
        Ok(Some(match heard {
            Some(heard) => (number, heard),
            None => (
                None,
                Heard {
                    from: self.target,
                    error: None,
                    ttl: None,
                },
            ),
        }))
    }

    /// The next echo reply, with its number.
    fn read_reply(&self) -> io::Result<Option<(Option<u16>, Heard)>> {
        let mut message = Message::new();
        let length = match message.read(&self.socket, 0) {
            Ok(Some(length)) => length,
            Ok(None) => return Ok(None),
            // The error of a packet, which the error queue says better.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::HostUnreachable
                        | io::ErrorKind::NetworkUnreachable
                        | io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::PermissionDenied
                ) =>
            {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        let mut ttl = None;
        message.each_control(|level, kind, data| {
            let hops = (level, kind) == (libc::IPPROTO_IP, libc::IP_TTL)
                || (level, kind) == (libc::IPPROTO_IPV6, libc::IPV6_HOPLIMIT);
            if let (true, Some(bytes)) = (hops, data.first_chunk::<4>()) {
                ttl = u8::try_from(c_int::from_ne_bytes(*bytes)).ok();
            }
        });
        let number = if self.udp {
            None
        } else {
            number_in(&message.data[..length])
        };
        Ok(Some((
            number,
            Heard {
                from: message.name().unwrap_or(self.target),
                error: None,
                ttl,
            },
        )))
    }

    fn set(&self, level: c_int, option: c_int, value: c_int) -> io::Result<()> {
        // SAFETY: the value lives through the call, with its own size.
        let result = unsafe {
            libc::setsockopt(
                self.socket.as_raw_fd(),
                level,
                option,
                (&raw const value).cast(),
                size_of::<c_int>() as libc::socklen_t,
            )
        };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn open(v6: bool, protocol: c_int) -> io::Result<OwnedFd> {
    let family = if v6 { libc::AF_INET6 } else { libc::AF_INET };
    let kind = libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
    // SAFETY: takes numbers only; the descriptor it returns is ours alone.
    unsafe {
        match libc::socket(family, kind, protocol) {
            -1 => Err(io::Error::last_os_error()),
            socket => Ok(OwnedFd::from_raw_fd(socket)),
        }
    }
}

/// The system knows such sockets, but not for this user.
fn refused_by_right(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::EACCES | libc::EPERM | libc::EPROTONOSUPPORT)
    )
}

fn no_socket(error: io::Error) -> String {
    if error.raw_os_error() == Some(libc::EAFNOSUPPORT) {
        return "IPv6 is turned off on this computer.".into();
    }
    format!("This Linux gave no socket for it: {error}")
}

/// The number in an echo packet.
fn number_in(packet: &[u8]) -> Option<u16> {
    let bytes = packet.get(HEADER - 2..HEADER)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

/// The address a `sockaddr` holds, if it is an IP one.
fn address_in(bytes: &[u8]) -> Option<SocketAddr> {
    let family = u16::from_ne_bytes(*bytes.first_chunk::<2>()?);
    match c_int::from(family) {
        libc::AF_INET if bytes.len() >= size_of::<libc::sockaddr_in>() => {
            // SAFETY: long enough, and read without asking for alignment.
            let v4 = unsafe { bytes.as_ptr().cast::<libc::sockaddr_in>().read_unaligned() };
            let ip = Ipv4Addr::from(v4.sin_addr.s_addr.to_ne_bytes());
            Some(SocketAddrV4::new(ip, u16::from_be(v4.sin_port)).into())
        }
        libc::AF_INET6 if bytes.len() >= size_of::<libc::sockaddr_in6>() => {
            // SAFETY: as above.
            let v6 = unsafe { bytes.as_ptr().cast::<libc::sockaddr_in6>().read_unaligned() };
            let ip = Ipv6Addr::from(v6.sin6_addr.s6_addr);
            Some(SocketAddrV6::new(ip, u16::from_be(v6.sin6_port), 0, v6.sin6_scope_id).into())
        }
        _ => None,
    }
}

/// Room for one message with who sent it and what the kernel says about it.
struct Message {
    data: [u8; 256],
    name: libc::sockaddr_storage,
    name_length: usize,
    /// In words, so that the headers in it are aligned.
    control: [u64; 64],
    control_length: usize,
}

impl Message {
    fn new() -> Self {
        Self {
            data: [0; 256],
            // SAFETY: all zeros is a `sockaddr_storage` of no family.
            name: unsafe { zeroed() },
            name_length: 0,
            control: [0; 64],
            control_length: 0,
        }
    }

    /// Reads the next one, without waiting; how long its data is.
    fn read(&mut self, socket: &OwnedFd, flags: c_int) -> io::Result<Option<usize>> {
        let mut part = libc::iovec {
            iov_base: self.data.as_mut_ptr().cast::<c_void>(),
            iov_len: self.data.len(),
        };
        // SAFETY: all zeros is an empty header; its pointers are set to room
        // that lives through the call, each with its own size.
        let (read, header) = unsafe {
            let mut header: libc::msghdr = zeroed();
            header.msg_name = (&raw mut self.name).cast();
            header.msg_namelen = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
            header.msg_iov = &mut part;
            header.msg_iovlen = 1;
            header.msg_control = self.control.as_mut_ptr().cast();
            header.msg_controllen = size_of::<[u64; 64]>() as _;
            let read = libc::recvmsg(socket.as_raw_fd(), &mut header, flags | libc::MSG_DONTWAIT);
            (read, header)
        };
        let Ok(length) = usize::try_from(read) else {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::WouldBlock => Ok(None),
                _ => Err(error),
            };
        };
        self.name_length = header.msg_namelen as usize;
        self.control_length = header.msg_controllen as usize;
        Ok(Some(length))
    }

    fn name(&self) -> Option<SocketAddr> {
        let length = self.name_length.min(size_of::<libc::sockaddr_storage>());
        // SAFETY: plain bytes, no more of them than there are.
        address_in(unsafe {
            std::slice::from_raw_parts((&raw const self.name).cast::<u8>(), length)
        })
    }

    /// Calls `each` with the level, the kind and the data of every control
    /// message.
    fn each_control(&self, mut each: impl FnMut(c_int, c_int, &[u8])) {
        // SAFETY: the header names this message's own room and what the
        // kernel wrote there, which the CMSG functions walk.
        unsafe {
            let mut header: libc::msghdr = zeroed();
            header.msg_control = self.control.as_ptr().cast_mut().cast();
            header.msg_controllen = self.control_length as _;
            let mut control = libc::CMSG_FIRSTHDR(&header);
            while !control.is_null() {
                let start = libc::CMSG_LEN(0) as usize;
                let length = ((*control).cmsg_len as usize).saturating_sub(start);
                let data = std::slice::from_raw_parts(libc::CMSG_DATA(control), length);
                each((*control).cmsg_level, (*control).cmsg_type, data);
                control = libc::CMSG_NXTHDR(&header, control);
            }
        }
    }
}
