//! Reading a loopback socket within a time, without a read timeout (#394).
//!
//! The virtual serial ports and the devices on them are loopback sockets.
//! Read with a timeout (`set_read_timeout`), a read on Windows whose timeout
//! ran out just as bytes arrived once failed with `ERROR_IO_PENDING` (997,
//! "Overlapped I/O operation is in progress"): the ZMODEM device took it for
//! the line's end and stopped, and the session waited for it in vain
//! (`zmodem_transfer::a_second_yes_never_answers_the_next_question`, about
//! one run in 2000). Here the socket is first polled for something to read,
//! and read only then, at once: no read ever waits on a timeout.

use std::io::{self, Read};
use std::net::TcpStream;
use std::time::Duration;

/// Reads what `stream` has, waiting at most `limit` for something: `None` if
/// nothing came in time, `Some(0)` at the end of the stream.
pub fn read_within(
    stream: &TcpStream,
    buffer: &mut [u8],
    limit: Duration,
) -> io::Result<Option<usize>> {
    if !readable(stream, limit)? {
        return Ok(None);
    }
    let mut stream = stream;
    stream.read(buffer).map(Some)
}

/// Whether `stream` has something to read (bytes, its end or an error)
/// within `limit`.
#[cfg(windows)]
fn readable(stream: &TcpStream, limit: Duration) -> io::Result<bool> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        WSAGetLastError, WSAPoll, POLLRDNORM, SOCKET_ERROR, WSAPOLLFD,
    };
    let mut poll = WSAPOLLFD {
        fd: stream.as_raw_socket() as _,
        events: POLLRDNORM,
        revents: 0,
    };
    let millis = i32::try_from(limit.as_millis()).unwrap_or(i32::MAX);
    // SAFETY: one valid WSAPOLLFD, for a socket `stream` keeps open.
    let ready = unsafe { WSAPoll(&mut poll, 1, millis) };
    if ready == SOCKET_ERROR {
        // SAFETY: no arguments; reads this thread's last error.
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    Ok(ready > 0)
}

#[cfg(unix)]
fn readable(stream: &TcpStream, limit: Duration) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let mut poll = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = libc::c_int::try_from(limit.as_millis()).unwrap_or(libc::c_int::MAX);
    loop {
        // SAFETY: one valid pollfd, for a descriptor `stream` keeps open.
        let ready = unsafe { libc::poll(&mut poll, 1, millis) };
        if ready >= 0 {
            return Ok(ready > 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
