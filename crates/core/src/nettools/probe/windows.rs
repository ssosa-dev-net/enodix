//! Ping and traceroute through Windows' own ICMP functions, which need no
//! administrator rights.

use std::ffi::c_void;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::ptr::null;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    Icmp6CreateFile, Icmp6SendEcho2, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
    ICMPV6_ECHO_REPLY_LH, ICMP_ECHO_REPLY, IP_DEST_HOST_UNREACHABLE, IP_DEST_NET_UNREACHABLE,
    IP_DEST_PORT_UNREACHABLE, IP_DEST_PROHIBITED, IP_HOP_LIMIT_EXCEEDED, IP_OPTION_INFORMATION,
    IP_REQ_TIMED_OUT, IP_STATUS_BASE, IP_SUCCESS, IP_TIME_EXCEEDED, IP_TTL_EXPIRED_REASSEM,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET6, SOCKADDR_IN6};

use super::{refused, written, Answer, DATA, NO_HOST, NO_ROUTE};

const USUAL_HOPS: u8 = 128;

/// Room for a reply, its data, an ICMP error's 8 bytes and the status block
/// that `Icmp6SendEcho2` wants; in words, so that it is aligned.
type Reply = [u64; 64];

pub(super) struct Prober {
    target: SocketAddr,
    handle: HANDLE,
}

// Used by one thread at a time (`ask` takes it mutably).
unsafe impl Send for Prober {}

impl Prober {
    pub(super) fn new(target: SocketAddr, _trace: bool) -> Result<Self, String> {
        // SAFETY: neither takes anything; the handle is closed on drop.
        let handle = unsafe {
            if target.is_ipv4() {
                IcmpCreateFile()
            } else {
                Icmp6CreateFile()
            }
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(format!(
                "Windows does not let this computer ping: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(Self { target, handle })
    }

    pub(super) fn note(&self) -> Option<String> {
        None
    }

    pub(super) fn ask(&mut self, hops: Option<u8>, timeout: Duration) -> io::Result<Answer> {
        let options = IP_OPTION_INFORMATION {
            Ttl: hops.unwrap_or(USUAL_HOPS),
            ..Default::default()
        };
        let mut reply: Reply = [0; 64];
        let timeout = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        let started = Instant::now();
        // SAFETY: the handle is open, the data, the options and the reply's
        // room outlive the calls, which wait for the answer (no event, no
        // routine), and the sizes are theirs.
        let count = unsafe {
            match self.target {
                SocketAddr::V4(v4) => IcmpSendEcho(
                    self.handle,
                    u32::from_ne_bytes(v4.ip().octets()),
                    DATA.as_ptr().cast(),
                    DATA.len() as u16,
                    &options,
                    reply.as_mut_ptr().cast(),
                    size_of::<Reply>() as u32,
                    timeout,
                ),
                SocketAddr::V6(v6) => Icmp6SendEcho2(
                    self.handle,
                    std::ptr::null_mut(),
                    None,
                    null::<c_void>(),
                    &any_source(),
                    &socket_address(&v6),
                    DATA.as_ptr().cast(),
                    DATA.len() as u16,
                    &options,
                    reply.as_mut_ptr().cast(),
                    size_of::<Reply>() as u32,
                    timeout,
                ),
            }
        };
        let error = io::Error::last_os_error();
        let millis = started.elapsed().as_secs_f64() * 1000.0;
        // Without a reply the status is the error; an IPv6 one can be in
        // the reply too.
        let status_of_error = error
            .raw_os_error()
            .and_then(|code| u32::try_from(code).ok())
            .filter(|code| (IP_STATUS_BASE..IP_STATUS_BASE + 100).contains(code));
        let (from, status, ttl) = if count == 0 {
            match status_of_error {
                Some(status) => (None, status, None),
                None => return Err(error),
            }
        } else {
            // SAFETY: a count that is not 0 says that a reply of this kind
            // is at the start of the room, which is aligned for it.
            unsafe {
                match self.target {
                    SocketAddr::V4(_) => {
                        let reply = reply.as_ptr().cast::<ICMP_ECHO_REPLY>().read();
                        let from = Ipv4Addr::from(reply.Address.to_ne_bytes());
                        (
                            Some(SocketAddr::from((from, 0))),
                            reply.Status,
                            Some(reply.Options.Ttl),
                        )
                    }
                    SocketAddr::V6(_) => {
                        let reply = reply.as_ptr().cast::<ICMPV6_ECHO_REPLY_LH>().read();
                        let words = reply.Address.sin6_addr;
                        let from = Ipv6Addr::from(words.map(u16::from_be));
                        let scope = reply.Address.sin6_scope_id;
                        let from = SocketAddrV6::new(from, 0, 0, scope).into();
                        (Some(from), reply.Status, None)
                    }
                }
            }
        };
        Ok(answer(from, status, ttl, millis))
    }
}

impl Drop for Prober {
    fn drop(&mut self) {
        // SAFETY: open since `new`, closed once.
        unsafe { IcmpCloseHandle(self.handle) };
    }
}

fn answer(from: Option<SocketAddr>, status: u32, ttl: Option<u8>, millis: f64) -> Answer {
    match (status, from) {
        (IP_SUCCESS, Some(from)) => Answer::Reply {
            from: written(&from),
            millis,
            ttl,
        },
        (IP_HOP_LIMIT_EXCEEDED | IP_TIME_EXCEEDED, Some(from)) => Answer::Passed {
            from: written(&from),
            millis,
        },
        (IP_REQ_TIMED_OUT | IP_TTL_EXPIRED_REASSEM, _) => Answer::Silent,
        (status, from) => {
            let what = match status {
                IP_DEST_NET_UNREACHABLE => NO_ROUTE.into(),
                IP_DEST_HOST_UNREACHABLE => NO_HOST.into(),
                // "Prohibited" and "protocol unreachable" are one number.
                IP_DEST_PROHIBITED | IP_DEST_PORT_UNREACHABLE => {
                    "refused there, probably by a firewall or an access list".into()
                }
                status => format!("it cannot be delivered (Windows says {status})"),
            };
            match from {
                Some(from) => refused(from, what),
                None => Answer::Refused { from: None, what },
            }
        }
    }
}

fn any_source() -> SOCKADDR_IN6 {
    SOCKADDR_IN6 {
        sin6_family: AF_INET6,
        ..Default::default()
    }
}

fn socket_address(address: &SocketAddrV6) -> SOCKADDR_IN6 {
    let mut socket = any_source();
    socket.sin6_addr.u.Byte = address.ip().octets();
    socket.Anonymous.sin6_scope_id = address.scope_id();
    socket
}
