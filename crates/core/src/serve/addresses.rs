//! This computer's addresses, for choosing where a server listens (#137):
//! loopback is no use to a device, so the server is offered the address
//! that faces an open session's device, and the others the machine has.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

use serde::Serialize;

use crate::session::{DeviceReach, SessionDevice, SessionManager};

/// An address a server can listen on, as its start form offers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferedAddress {
    pub address: IpAddr,
    pub interface: String,
    /// It faces the device of an open session.
    pub faces_a_device: bool,
}

/// What a server's start form offers for where it listens and whom it
/// answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressOffer {
    pub addresses: Vec<OfferedAddress>,
    /// The one to choose first: the address facing an open session's
    /// device, else the first that is not loopback.
    pub suggested: Option<IpAddr>,
    /// The open sessions' devices, and how each is reached: only those
    /// reached straight are answered by themselves (#352).
    pub devices: Vec<SessionDevice>,
}

/// The machine's addresses, the one facing the open sessions' devices
/// first. No name is looked up: only the addresses the sessions reached
/// straight are known (#352).
pub fn offer_addresses(sessions: &SessionManager) -> AddressOffer {
    let devices = sessions.session_devices();
    let mut facing = Vec::new();
    for device in &devices {
        if let DeviceReach::Direct { address } = device.reach {
            if let Some(local) = address_facing(address) {
                if !facing.contains(&local) {
                    facing.push(local);
                }
            }
        }
    }
    let mut addresses: Vec<OfferedAddress> = machine_addresses()
        .into_iter()
        .map(|entry| OfferedAddress {
            faces_a_device: facing.contains(&entry.address),
            address: entry.address,
            interface: entry.interface,
        })
        .collect();
    for local in &facing {
        if !addresses.iter().any(|entry| entry.address == *local) {
            addresses.push(OfferedAddress {
                address: *local,
                interface: String::new(),
                faces_a_device: true,
            });
        }
    }
    let suggested = facing
        .iter()
        .find(|address| !address.is_loopback())
        .or(facing.first())
        .copied()
        .or_else(|| {
            addresses
                .iter()
                .find(|entry| !entry.address.is_loopback())
                .or(addresses.first())
                .map(|entry| entry.address)
        });
    AddressOffer {
        addresses,
        suggested,
        devices,
    }
}

/// An address of one of this computer's network interfaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAddress {
    pub address: IpAddr,
    /// The interface's name, as the system gives it (`Ethernet`, `eth0`).
    pub interface: String,
}

/// The addresses of this computer's interfaces that are up: IPv4 first,
/// loopback last. IPv6 link-local addresses (`fe80::`) are left out: a
/// server cannot be bound to one without naming its interface.
pub fn machine_addresses() -> Vec<LocalAddress> {
    let mut found = platform::interface_addresses();
    found.retain(|entry| !is_ipv6_link_local(entry.address) && !entry.address.is_unspecified());
    found.sort_by_key(|entry| (entry.address.is_loopback(), entry.address.is_ipv6()));
    let mut seen = std::collections::HashSet::new();
    found.retain(|entry| seen.insert(entry.address));
    found
}

/// The address of this computer that the system would send from to reach
/// `device`: the one a device there can reach the computer at. Nothing is
/// sent (a UDP socket is only connected). `None` if there is no route.
pub fn address_facing(device: IpAddr) -> Option<IpAddr> {
    let any: IpAddr = if device.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    let socket = UdpSocket::bind(SocketAddr::new(any, 0)).ok()?;
    socket.connect(SocketAddr::new(device, 9)).ok()?;
    let local = socket.local_addr().ok()?.ip();
    (!local.is_unspecified()).then_some(local)
}

fn is_ipv6_link_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
        IpAddr::V4(_) => false,
    }
}

#[cfg(windows)]
mod platform {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC};

    use super::LocalAddress;

    pub(super) fn interface_addresses() -> Vec<LocalAddress> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        // u64 for the alignment of the structures written into it.
        let mut buffer: Vec<u64> = vec![0; 2048];
        let mut result = NO_ERROR;
        for _ in 0..4 {
            let mut size = (buffer.len() * 8) as u32;
            // SAFETY: the buffer is `size` bytes long and aligned for
            // IP_ADAPTER_ADDRESSES_LH; the call writes at most `size` bytes.
            result = unsafe {
                GetAdaptersAddresses(
                    u32::from(AF_UNSPEC),
                    flags,
                    std::ptr::null(),
                    buffer.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            if result == ERROR_BUFFER_OVERFLOW {
                buffer = vec![0; (size as usize).div_ceil(8) + 1];
                continue;
            }
            break;
        }
        if result != NO_ERROR {
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut adapter = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: the list was written by GetAdaptersAddresses into
        // `buffer`, which outlives this walk; each pointer is null or
        // points into it.
        unsafe {
            while !adapter.is_null() {
                let entry = &*adapter;
                if entry.OperStatus == IfOperStatusUp {
                    let name = wide_string(entry.FriendlyName);
                    let mut unicast = entry.FirstUnicastAddress;
                    while !unicast.is_null() {
                        let address = &(*unicast).Address;
                        if let Some(ip) =
                            socket_address(address.lpSockaddr.cast(), address.iSockaddrLength)
                        {
                            found.push(LocalAddress {
                                address: ip,
                                interface: name.clone(),
                            });
                        }
                        unicast = (*unicast).Next;
                    }
                }
                adapter = entry.Next;
            }
        }
        found
    }

    /// The address in a `SOCKADDR_IN` or `SOCKADDR_IN6` of `length` bytes.
    unsafe fn socket_address(pointer: *const u8, length: i32) -> Option<IpAddr> {
        if pointer.is_null() || length < 2 {
            return None;
        }
        let bytes = std::slice::from_raw_parts(pointer, length as usize);
        let family = u16::from_ne_bytes([bytes[0], bytes[1]]);
        if family == AF_INET && bytes.len() >= 8 {
            Some(Ipv4Addr::new(bytes[4], bytes[5], bytes[6], bytes[7]).into())
        } else if family == AF_INET6 && bytes.len() >= 24 {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&bytes[8..24]);
            Some(Ipv6Addr::from(octets).into())
        } else {
            None
        }
    }

    unsafe fn wide_string(pointer: *const u16) -> String {
        if pointer.is_null() {
            return String::new();
        }
        let mut length = 0;
        while *pointer.add(length) != 0 && length < 512 {
            length += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(pointer, length))
    }
}

#[cfg(unix)]
mod platform {
    use std::ffi::CStr;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::LocalAddress;

    pub(super) fn interface_addresses() -> Vec<LocalAddress> {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills `list` with a list freed below.
        if unsafe { libc::getifaddrs(&mut list) } != 0 {
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut entry = list;
        // SAFETY: each entry and its address were written by getifaddrs
        // and stay valid until freeifaddrs.
        unsafe {
            while !entry.is_null() {
                let current = &*entry;
                let up = current.ifa_flags & (libc::IFF_UP as libc::c_uint) != 0;
                if up && !current.ifa_addr.is_null() {
                    let name = if current.ifa_name.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(current.ifa_name)
                            .to_string_lossy()
                            .into_owned()
                    };
                    let family = i32::from((*current.ifa_addr).sa_family);
                    let address: Option<IpAddr> = if family == libc::AF_INET {
                        let v4 = &*current.ifa_addr.cast::<libc::sockaddr_in>();
                        Some(Ipv4Addr::from(v4.sin_addr.s_addr.to_ne_bytes()).into())
                    } else if family == libc::AF_INET6 {
                        let v6 = &*current.ifa_addr.cast::<libc::sockaddr_in6>();
                        Some(Ipv6Addr::from(v6.sin6_addr.s6_addr).into())
                    } else {
                        None
                    };
                    if let Some(address) = address {
                        found.push(LocalAddress {
                            address,
                            interface: name,
                        });
                    }
                }
                entry = current.ifa_next;
            }
            libc::freeifaddrs(list);
        }
        found
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    pub(super) fn interface_addresses() -> Vec<super::LocalAddress> {
        Vec::new()
    }
}
