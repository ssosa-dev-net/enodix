//! Serial port names (#90): only a port's name is opened, never a network
//! path, a file or any other device.
//!
//! The rules of both systems are checked on every system (they are plain
//! text rules), what must be accepted as carefully as what must be refused:
//! a rule too tight breaks serial for everyone. The `system_*` tests go
//! through the real driver, but only with names that are refused before it
//! is called or that no machine has; no real port is opened.

mod support;

use std::fs;

use enodix_core::session::{
    CloseReason, OpenError, PortNameRule, SerialParameters, SerialPorts, SerialTarget,
    SessionEvents, SessionManager, SessionState, SessionTarget, SystemSerialPorts, TerminalSize,
    MAX_PORT_NAME_LEN,
};
use enodix_core::workspace::{EditError, Settings, Workspace};
use support::workspaces::{fixture_copy, read};
use support::{known_hosts, next_state};
use tempfile::TempDir;

const SIZE: TerminalSize = TerminalSize { cols: 80, rows: 24 };

const WINDOWS_PORTS: &[&str] = &[
    "COM1",
    "COM3",
    "COM10",
    "COM250",
    "com7",
    r"\\.\COM3",
    r"\\.\COM10",
    // A com0com pair's ends.
    "CNCA0",
    "CNCB0",
    r"\\.\CNCA0",
];

const NOT_WINDOWS_PORTS: &[&str] = &[
    "",
    r"\\server\share\file",
    r"\\127.0.0.1\c$\x",
    r"\\?\COM3",
    r"\\?\UNC\server\share",
    r"\\.\pipe\name",
    r"\\.\C:",
    r"\\.\",
    r"\\.\..",
    r"\\.\.",
    r"C:\Windows\win.ini",
    "C:",
    "COM3:",
    r"..\COM3",
    "./COM3",
    "//server/share",
    "/dev/ttyUSB0",
    "COM 3",
    "COM3\0",
    "..",
];

const UNIX_PORTS: &[&str] = &[
    "/dev/ttyUSB0",
    "/dev/ttyACM0",
    "/dev/ttyAMA0",
    "/dev/ttyS0",
    "/dev/ttyS63",
    "/dev/cu.usbserial-1410",
    "/dev/cu.Bluetooth-Incoming-Port",
    "/dev/tty.usbserial-A10K",
    "/dev/cu.usbserial-A10K",
    "/dev/cuaU0",
    "/dev/pts/3",
    "/dev/serial/by-id/usb-FTDI_FT232R_USB_UART_A10K-if00-port0",
    "/dev/serial/by-path/pci-0000:00:14.0-usb-0:1:1.0-port0",
];

const NOT_UNIX_PORTS: &[&str] = &[
    "",
    "COM3",
    "ttyUSB0",
    "dev/ttyUSB0",
    "/dev/zero",
    "/dev/null",
    "/dev/shm/x",
    "/dev/ptmx",
    "/dev/sda",
    "/dev/watchdog",
    "/dev/tty/../shm/x",
    "/dev/ttyUSB0/../../etc/passwd",
    "/dev/serial/../shm/x",
    "/dev/pts/../shm/x",
    "/dev/pts/",
    "/dev/serial/",
    // Terminals that are no serial ports (#202): the controlling terminal
    // of the app itself, the Linux virtual consoles, a new pty master.
    "/dev/tty",
    "/dev/cu",
    "/dev/tty0",
    "/dev/tty1",
    "/dev/tty7",
    "/dev/tty12",
    "/dev/tty63",
    "/dev/tty64",
    "/dev/tty0123456789",
    "/dev/pts/ptmx",
    "/dev/pts/abc",
    // Not devices: something below a device, or below a terminal's folder.
    "/dev/ttyUSB0/x",
    "/dev/tty/x",
    "/dev/cu/x",
    "/dev/pts/3/x",
    "/etc/passwd",
    "/tmp/tty",
    "//dev/ttyUSB0",
    "/dev//ttyUSB0",
    "/dev/ttyUSB0\0",
    r"\\server\share",
];

#[test]
fn windows_port_names_are_accepted_by_the_windows_rule() {
    for name in WINDOWS_PORTS {
        assert_eq!(PortNameRule::Windows.problem(name), None, "{name:?}");
    }
}

#[test]
fn anything_else_is_refused_by_the_windows_rule_saying_what_a_port_looks_like() {
    for name in NOT_WINDOWS_PORTS {
        let problem = PortNameRule::Windows
            .problem(name)
            .unwrap_or_else(|| panic!("{name:?} was accepted"));
        assert!(problem.contains("COM3"), "{name:?}: {problem}");
    }
}

#[test]
fn unix_port_names_are_accepted_by_the_unix_rule() {
    for name in UNIX_PORTS {
        assert_eq!(PortNameRule::Unix.problem(name), None, "{name:?}");
    }
}

#[test]
fn anything_else_is_refused_by_the_unix_rule_saying_what_a_port_looks_like() {
    for name in NOT_UNIX_PORTS {
        let problem = PortNameRule::Unix
            .problem(name)
            .unwrap_or_else(|| panic!("{name:?} was accepted"));
        assert!(problem.contains("/dev/ttyUSB0"), "{name:?}: {problem}");
    }
}

#[test]
fn a_refused_terminal_says_what_a_port_is_not_and_a_real_port_has_nothing_to_say() {
    for name in ["/dev/tty", "/dev/cu", "/dev/tty1", "/dev/pts/ptmx"] {
        let problem = PortNameRule::Unix.problem(name).unwrap();
        assert!(problem.contains("virtual console"), "{name:?}: {problem}");
    }
    for name in ["/dev/ttyS0", "/dev/pts/3"] {
        assert_eq!(PortNameRule::Unix.problem(name), None, "{name:?}");
    }
}

#[test]
fn the_length_cap_counts_and_says_bytes() {
    // 108 characters of three bytes each: 324 bytes.
    let name = format!("/dev/tty{}", "日".repeat(108));
    let problem = PortNameRule::Unix.problem(&name).unwrap();
    assert!(
        problem.contains("at most 256 bytes") && problem.contains("has 332"),
        "{problem}"
    );
}

#[test]
fn a_name_is_at_most_a_few_hundred_characters_under_both_rules() {
    assert_eq!(MAX_PORT_NAME_LEN, 256);
    let unix = |length: usize| format!("/dev/tty{}", "A".repeat(length - "/dev/tty".len()));
    assert_eq!(PortNameRule::Unix.problem(&unix(MAX_PORT_NAME_LEN)), None);
    let problem = PortNameRule::Unix
        .problem(&unix(MAX_PORT_NAME_LEN + 1))
        .expect("one byte too long");
    assert!(problem.contains("at most 256 bytes"), "{problem}");
    let windows = |length: usize| "C".repeat(length);
    assert_eq!(
        PortNameRule::Windows.problem(&windows(MAX_PORT_NAME_LEN)),
        None
    );
    let problem = PortNameRule::Windows
        .problem(&windows(MAX_PORT_NAME_LEN + 1))
        .expect("one byte too long");
    assert!(problem.contains("at most 256 bytes"), "{problem}");
    // A workspace cannot hold one either, whatever the system.
    assert!(PortNameRule::fits_any(&unix(MAX_PORT_NAME_LEN)));
    assert!(!PortNameRule::fits_any(&unix(MAX_PORT_NAME_LEN + 1)));
    assert!(!PortNameRule::fits_any(&windows(MAX_PORT_NAME_LEN + 1)));
}

#[test]
fn this_system_uses_its_own_rule() {
    let expected = if cfg!(windows) {
        PortNameRule::Windows
    } else {
        PortNameRule::Unix
    };
    assert_eq!(PortNameRule::this_system(), expected);
}

#[test]
fn every_port_the_system_lists_is_accepted() {
    // Whatever this machine has (maybe nothing); nothing is opened.
    let rule = PortNameRule::this_system();
    for port in SystemSerialPorts.list().unwrap() {
        assert_eq!(rule.problem(&port.name), None, "{}", port.name);
    }
}

// --- The workspace ---

#[test]
fn a_workspace_port_that_is_no_port_name_is_a_problem_of_its_file() {
    let temp = TempDir::new().unwrap();
    let write = |file: &str, text: &str| fs::write(temp.path().join(file), text).unwrap();
    write(
        "share.yaml",
        "address: 1.1.1.1\nserial:\n  port: '\\\\server\\share\\x'\n",
    );
    write(
        "zero.yaml",
        "address: 1.1.1.2\nserial:\n  port: /dev/zero\n",
    );
    write(
        "up.yaml",
        "address: 1.1.1.3\nserial:\n  port: /dev/tty/../shm/x\n",
    );
    // A workspace is shared between Windows and Linux computers: both
    // systems' names load everywhere, and each is refused when opened on
    // the other.
    write("win.yaml", "address: 1.1.1.4\nserial:\n  port: COM10\n");
    write(
        "prefixed.yaml",
        "address: 1.1.1.5\nserial:\n  port: '\\\\.\\CNCA0'\n",
    );
    write(
        "linux.yaml",
        "address: 1.1.1.6\nserial:\n  port: /dev/ttyUSB0\n",
    );
    // Terminals that are no serial ports.
    write("tty.yaml", "address: 1.1.1.8\nserial:\n  port: /dev/tty\n");
    write(
        "console.yaml",
        "address: 1.1.1.9\nserial:\n  port: /dev/tty3\n",
    );
    write(
        "ptmx.yaml",
        "address: 1.1.1.10\nserial:\n  port: /dev/pts/ptmx\n",
    );
    write(
        "by-id.yaml",
        "address: 1.1.1.7\nserial:\n  port: /dev/serial/by-id/usb-FTDI-if00\n",
    );

    let workspace = Workspace::open(temp.path()).unwrap();

    let mut problems: Vec<String> = workspace.problems().iter().map(|p| p.to_string()).collect();
    problems.sort();
    let expected = |file: &str| {
        format!(
            "{file}: `serial.port` must be the name of a serial port, such as COM3 or /dev/ttyUSB0"
        )
    };
    assert_eq!(
        problems,
        [
            expected("console.yaml"),
            expected("ptmx.yaml"),
            expected("share.yaml"),
            expected("tty.yaml"),
            expected("up.yaml"),
            expected("zero.yaml")
        ]
    );
}

#[test]
fn setting_a_port_that_is_no_port_name_is_refused_and_the_file_is_untouched() {
    let (_temp, root) = fixture_copy("edit");
    let mut workspace = Workspace::open(&root).unwrap();
    let before = read(&root, "_folder.yaml");
    for name in [r"\\server\share\x", "/dev/zero", "C:\\x.txt"] {
        let mut settings = Settings::default();
        settings.serial.port = Some(name.into());
        let error = workspace.write_folder_settings("", &settings).unwrap_err();
        assert!(matches!(error, EditError::Invalid(_)), "{name:?}: {error}");
        assert!(error.to_string().contains("COM3"), "{error}");
    }
    assert_eq!(read(&root, "_folder.yaml"), before);
    for name in ["/dev/tty", "/dev/tty5", "/dev/pts/ptmx"] {
        let mut settings = Settings::default();
        settings.serial.port = Some(name.into());
        let error = workspace.write_folder_settings("", &settings).unwrap_err();
        assert!(matches!(error, EditError::Invalid(_)), "{name:?}: {error}");
    }
    assert_eq!(read(&root, "_folder.yaml"), before);
    for name in ["COM10", "/dev/ttyUSB0", "/dev/ttyS0", "/dev/pts/3"] {
        let mut settings = Settings::default();
        settings.serial.port = Some(name.into());
        workspace
            .write_folder_settings("", &settings)
            .unwrap_or_else(|error| panic!("{name:?}: {error}"));
    }
}

// --- Opening (quick connect and saved hosts alike) ---

fn target(port: &str) -> SessionTarget {
    SessionTarget::Serial(SerialTarget {
        port: port.into(),
        parameters: SerialParameters::default(),
    })
}

async fn open_failure(port: &str) -> String {
    let manager = SessionManager::new(known_hosts());
    let (_id, mut events) = manager.open(target(port), SIZE);
    assert_eq!(next_state(&mut events).await, SessionState::Connecting);
    match closed_reason(&mut events).await {
        CloseReason::Failed(OpenError::SerialPort { reason, .. }) => reason,
        other => panic!("{port:?}: {other:?}"),
    }
}

async fn closed_reason(events: &mut SessionEvents) -> CloseReason {
    loop {
        if let SessionState::Closed(reason) = next_state(events).await {
            return reason;
        }
    }
}

fn refused_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &[
            r"\\127.0.0.1\enodix-test-share\COM3",
            r"\\?\UNC\127.0.0.1\enodix-test-share\COM3",
            r"\\.\pipe\enodix-test",
            "/dev/tty",
            "/dev/ttyUSB0",
        ]
    } else {
        &[
            "/dev/zero",
            "/dev/null",
            "/dev/shm/enodix-test",
            "/dev/tty/../shm/enodix-test",
            "/dev/ptmx",
            // Terminals that are no serial ports (#202), refused before
            // the driver could open the machine's own terminal.
            "/dev/tty",
            "/dev/tty0",
            "/dev/tty63",
            "/dev/pts/ptmx",
            "COM3",
        ]
    }
}

fn names_no_machine_has() -> &'static [&'static str] {
    if cfg!(windows) {
        &["COM250", r"\\.\COM251", "CNCA250", r"\\.\CNCB250"]
    } else {
        &[
            "/dev/ttyUSB250",
            "/dev/cu.enodix-test-none",
            "/dev/serial/by-id/enodix-test-none",
            "/dev/pts/999999",
        ]
    }
}

#[tokio::test]
async fn system_a_name_that_is_no_port_is_refused_before_the_driver_opens_it() {
    for name in refused_names() {
        let reason = open_failure(name).await;
        assert!(
            reason.contains("not the name of a serial port"),
            "{name:?}: {reason}"
        );
    }
}

#[tokio::test]
async fn system_a_port_name_that_no_machine_has_reaches_the_driver() {
    for name in names_no_machine_has() {
        let reason = open_failure(name).await;
        assert!(
            !reason.contains("not the name of a serial port"),
            "{name:?}: {reason}"
        );
    }
}

#[test]
fn system_the_driver_seam_refuses_the_name_itself() {
    // `SystemSerialPorts` is public: a caller other than a session is held
    // to the same rule.
    for name in refused_names() {
        let error = SystemSerialPorts
            .open(name, &SerialParameters::default())
            .err()
            .unwrap_or_else(|| panic!("{name:?} was opened"));
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{name:?}");
    }
}
