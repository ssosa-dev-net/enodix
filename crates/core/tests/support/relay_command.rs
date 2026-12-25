//! `enodix-test-relay`: a stand-in proxy command for the tests (#127). It
//! relays its standard input and output to a TCP address, as `nc host
//! port` or `ssh -W host:port` would, so that a session can be carried by
//! a real program the core starts.
//!
//! ```text
//! enodix-test-relay [--pid-file FILE] [--args-file FILE] [--cwd-file FILE] [--note TEXT] [--fail CODE] [--end CODE] [--linger] HOST PORT
//! ```
//!
//! - `--pid-file`: writes its process id there first (so a test can tell
//!   that it started, and whether it still runs).
//! - `--args-file`: writes its arguments there, one per line.
//! - `--cwd-file`: writes the folder it was started in there.
//! - `--note`: ignored but for the arguments file (where a test reads
//!   what `%h` or `%r` became).
//! - `--fail`: writes a line to its standard error and ends with `CODE`,
//!   connecting nowhere.
//! - `--end`: once the connection ended, writes a line to its standard
//!   error and ends with `CODE`, as `ssh -W` does when it lost its server.
//! - `--linger`: once the connection ended, waits a minute instead of
//!   ending (so that only being ended by the app ends it soon).
//!
//! Built as a binary of `enodix-core` for its tests only
//! (`CARGO_BIN_EXE_enodix-test-relay`); never shipped.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut pid_file = None;
    let mut args_file = None;
    let mut cwd_file = None;
    let mut fail = None;
    let mut end = None;
    let mut linger = false;
    let mut rest = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pid-file" => pid_file = args.next(),
            "--args-file" => args_file = args.next(),
            "--cwd-file" => cwd_file = args.next(),
            "--fail" => fail = args.next().and_then(|code| code.parse::<i32>().ok()),
            "--end" => end = args.next().and_then(|code| code.parse::<i32>().ok()),
            "--linger" => linger = true,
            // Only kept in the arguments file (`%h` there, say).
            "--note" => {
                args.next();
            }
            _ => rest.push(arg),
        }
    }
    if let Some(file) = pid_file {
        std::fs::write(file, std::process::id().to_string()).expect("the pid file is written");
    }
    if let Some(file) = args_file {
        let all: Vec<String> = std::env::args().skip(1).collect();
        std::fs::write(file, all.join("\n")).expect("the arguments file is written");
    }
    if let Some(file) = cwd_file {
        let folder = std::env::current_dir().expect("the current folder is known");
        std::fs::write(file, folder.display().to_string()).expect("the folder file is written");
    }
    let [host, port] = rest.as_slice() else {
        eprintln!("relay: usage: enodix-test-relay [options] HOST PORT");
        std::process::exit(2);
    };
    if let Some(code) = fail {
        eprintln!("relay: cannot reach {host} port {port}: told to fail");
        std::process::exit(code);
    }
    let socket = match TcpStream::connect((host.as_str(), port.parse::<u16>().unwrap_or(0))) {
        Ok(socket) => socket,
        Err(error) => {
            eprintln!("relay: cannot reach {host} port {port}: {error}");
            std::process::exit(1);
        }
    };
    let _ = socket.set_nodelay(true);
    let mut to_device = socket.try_clone().expect("the socket is cloned");
    let input = std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buffer = [0u8; 16 * 1024];
        loop {
            match stdin.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if to_device.write_all(&buffer[..read]).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = to_device.shutdown(Shutdown::Write);
    });
    let mut from_device = socket;
    let mut stdout = std::io::stdout().lock();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        match from_device.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if stdout.write_all(&buffer[..read]).is_err() || stdout.flush().is_err() {
                    break;
                }
            }
        }
    }
    drop(stdout);
    if let Some(code) = end {
        eprintln!("relay: connection closed by remote host");
        std::process::exit(code);
    }
    if linger {
        std::thread::sleep(Duration::from_secs(60));
    }
    let _ = input;
}
