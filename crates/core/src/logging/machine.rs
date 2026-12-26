//! Who is at this computer (#153, #363): the operating system account the
//! app runs as and the computer's name, for a log's header, a kept run and
//! the day's activity.
//!
//! Both are asked of the system: the account of the process's user id on
//! Unix, of the process's token on Windows (`DOMAIN\user`); the computer's
//! own name. Only when the system does not say are the environment
//! variables used (`USERNAME`, `USER`, `LOGNAME`; `COMPUTERNAME`,
//! `HOSTNAME`), which anyone starting the app can set; a user name taken
//! from them is marked as such ([`Machine::user_from_environment`]). The
//! system is asked on a thread of its own: until it has answered, the
//! environment's (marked) answer is used rather than waiting.

use std::fs;
use std::sync::{Once, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// The operating system user and the computer's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Machine {
    pub(crate) user: String,
    pub(crate) computer: String,
    /// The system did not say who the user is: `user` is what the
    /// environment says (or "unknown").
    pub(crate) user_from_environment: bool,
}

/// What the system said, once its lookup has finished.
static LOOKED_UP: OnceLock<Machine> = OnceLock::new();

/// The lookup's thread has been started.
static STARTED: Once = Once::new();

/// This computer's: what the system said, if its lookup has finished;
/// otherwise the environment's answer, marked as such. Never waits: asking
/// the system can take seconds (a domain controller or a directory that
/// does not answer), and this is called from places that must not stall,
/// such as a command on the interface's thread. The first call starts the
/// lookup if [`start_operator_lookup`] did not.
pub(crate) fn this_machine() -> Machine {
    if let Some(machine) = LOOKED_UP.get() {
        return machine.clone();
    }
    start_operator_lookup();
    resolve(None, None, env_var, read_file)
}

/// Starts asking the system who the user is and what the computer is
/// called, on a thread of its own, once per process. The app and the
/// headless binary call it as they start, so the answer is there by the
/// time anything is recorded (#363).
pub fn start_operator_lookup() {
    STARTED.call_once(|| {
        let started = thread::Builder::new()
            .name("operator lookup".into())
            .spawn(|| {
                let _ = LOOKED_UP.set(resolve(
                    system_user(),
                    system_computer(),
                    env_var,
                    read_file,
                ));
            });
        if let Err(error) = started {
            eprintln!("the operating system user cannot be looked up: {error}");
        }
    });
}

/// Starts the lookup ([`start_operator_lookup`]) and waits at most
/// `limit` for it; whether it finished. For tests, and for a caller that
/// may wait.
pub fn wait_for_operator_lookup(limit: Duration) -> bool {
    start_operator_lookup();
    let deadline = Instant::now() + limit;
    while LOOKED_UP.get().is_none() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

/// The name of this user's own folder in a log folder that several users have
/// (#176): that of the account, as the system says it, so that it is the same
/// each time. Unlike [`this_machine`] it waits for the system, the first time.
pub(crate) fn user_folder() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        let user = system_user().or_else(account_number);
        super::portable(&resolve(user, None, env_var, |_| None).user)
    })
}

/// The account of a user the system has no name for.
#[cfg(unix)]
fn account_number() -> Option<String> {
    // SAFETY: always succeeds.
    Some(format!("uid {}", unsafe { libc::geteuid() }))
}

#[cfg(not(unix))]
fn account_number() -> Option<String> {
    None
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn read_file(path: &str) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// The machine from what the system said, else from the environment
/// (`var`) and the files that hold the computer's name (`read`).
fn resolve(
    system_user: Option<String>,
    system_computer: Option<String>,
    var: impl Fn(&str) -> Option<String>,
    read: impl Fn(&str) -> Option<String>,
) -> Machine {
    let given = |value: Option<String>| {
        value
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let from_env = |names: &[&str]| names.iter().find_map(|name| given(var(name)));
    let (user, user_from_environment) = match given(system_user) {
        Some(user) => (user, false),
        None => (
            from_env(&["USERNAME", "USER", "LOGNAME"]).unwrap_or_else(|| "unknown".into()),
            true,
        ),
    };
    let computer = given(system_computer)
        .or_else(|| from_env(&["COMPUTERNAME", "HOSTNAME"]))
        .or_else(|| {
            ["/proc/sys/kernel/hostname", "/etc/hostname"]
                .iter()
                .find_map(|file| given(read(file)))
        })
        .unwrap_or_else(|| "unknown".into());
    Machine {
        user: super::one_line(&user),
        computer: super::one_line(&computer),
        user_from_environment,
    }
}

/// The name of the account of the process's effective user id.
#[cfg(unix)]
fn system_user() -> Option<String> {
    use std::ffi::CStr;
    // SAFETY: always succeeds.
    let uid = unsafe { libc::geteuid() };
    let mut buffer = vec![0u8; 1024];
    loop {
        // SAFETY: plain data, filled by the call.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: the buffer holds `buffer.len()` bytes; `entry` points into
        // it only while it lives.
        let status = unsafe {
            libc::getpwuid_r(
                uid,
                &mut entry,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut found,
            )
        };
        if status == libc::ERANGE && buffer.len() < 1 << 20 {
            let longer = buffer.len() * 4;
            buffer.resize(longer, 0);
            continue;
        }
        if status != 0 || found.is_null() || entry.pw_name.is_null() {
            return None;
        }
        // SAFETY: a NUL-terminated name in `buffer`.
        let name = unsafe { CStr::from_ptr(entry.pw_name) };
        return name.to_str().ok().map(str::to_owned);
    }
}

/// The computer's host name.
#[cfg(unix)]
fn system_computer() -> Option<String> {
    let mut buffer = vec![0u8; 256];
    // SAFETY: the buffer holds `buffer.len()` bytes.
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
        return None;
    }
    let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    String::from_utf8(buffer[..end].to_vec()).ok()
}

/// The account of the process's token, `DOMAIN\user`.
#[cfg(windows)]
pub(crate) fn system_user() -> Option<String> {
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, LookupAccountSidW, TokenUser, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: plain calls with valid out pointers; the token is closed
    // below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let name = (|| {
        let mut length = 0u32;
        // SAFETY: asks for the size only.
        unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut length) };
        // u64s, so that the TOKEN_USER read from it is aligned.
        let mut buffer = vec![0u64; (length as usize).div_ceil(8).max(1)];
        // SAFETY: the buffer holds `length` bytes.
        let read = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        };
        if read == 0 {
            return None;
        }
        // SAFETY: the call filled the buffer with a TOKEN_USER.
        let sid = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() }.User.Sid;
        let mut name = vec![0u16; 256];
        let mut domain = vec![0u16; 256];
        loop {
            let mut name_length = name.len() as u32;
            let mut domain_length = domain.len() as u32;
            let mut kind: SID_NAME_USE = 0;
            // SAFETY: the SID points into `buffer`; the lengths are the
            // buffers' own.
            let found = unsafe {
                LookupAccountSidW(
                    ptr::null(),
                    sid,
                    name.as_mut_ptr(),
                    &mut name_length,
                    domain.as_mut_ptr(),
                    &mut domain_length,
                    &mut kind,
                )
            };
            if found != 0 {
                let name = String::from_utf16_lossy(&name[..name_length as usize]);
                let domain = String::from_utf16_lossy(&domain[..domain_length as usize]);
                return Some(if domain.is_empty() {
                    name
                } else {
                    format!("{domain}\\{name}")
                });
            }
            // Too short: the call said how long each must be.
            let wanted = |length: u32, buffer: &Vec<u16>| length as usize > buffer.len();
            if (wanted(name_length, &name) || wanted(domain_length, &domain))
                && name_length < 1 << 16
                && domain_length < 1 << 16
            {
                name.resize((name_length as usize).max(name.len()), 0);
                domain.resize((domain_length as usize).max(domain.len()), 0);
                continue;
            }
            return None;
        }
    })();
    // SAFETY: opened above.
    unsafe { CloseHandle(token) };
    name
}

/// The computer's NetBIOS name (what `COMPUTERNAME` usually holds).
#[cfg(windows)]
fn system_computer() -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::ComputerNameNetBIOS;
    computer_name(ComputerNameNetBIOS)
}

/// The names this computer goes by: on Windows its short one, and the one
/// it has in the network, which may be longer.
pub(crate) fn system_computers() -> Vec<String> {
    #[cfg(windows)]
    let other =
        computer_name(windows_sys::Win32::System::SystemInformation::ComputerNameDnsHostname);
    #[cfg(not(windows))]
    let other = None;
    system_computer().into_iter().chain(other).collect()
}

#[cfg(windows)]
fn computer_name(
    which: windows_sys::Win32::System::SystemInformation::COMPUTER_NAME_FORMAT,
) -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::GetComputerNameExW;
    let mut buffer = vec![0u16; 256];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer holds `length` characters.
    if unsafe { GetComputerNameExW(which, buffer.as_mut_ptr(), &mut length) } == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

#[cfg(not(any(unix, windows)))]
fn system_user() -> Option<String> {
    None
}

#[cfg(not(any(unix, windows)))]
fn system_computer() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    fn no_files(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn what_the_system_says_wins_over_the_environment() {
        let machine = resolve(
            Some("CORP\\ana".into()),
            Some("NOC-7".into()),
            env(&[("USERNAME", "someone-else"), ("COMPUTERNAME", "ELSEWHERE")]),
            no_files,
        );
        assert_eq!(machine.user, "CORP\\ana");
        assert_eq!(machine.computer, "NOC-7");
        assert!(!machine.user_from_environment);
    }

    #[test]
    fn the_environment_is_a_fallback_and_marked_as_such() {
        let machine = resolve(
            None,
            None,
            env(&[("USER", "ana"), ("HOSTNAME", "noc-7")]),
            no_files,
        );
        assert_eq!(machine.user, "ana");
        assert_eq!(machine.computer, "noc-7");
        assert!(machine.user_from_environment);
    }

    #[test]
    fn nothing_at_all_is_unknown_and_still_marked() {
        let machine = resolve(Some("  ".into()), None, env(&[]), |file| {
            (file == "/etc/hostname").then(|| "box\n".to_owned())
        });
        assert_eq!(machine.user, "unknown");
        assert_eq!(machine.computer, "box");
        assert!(machine.user_from_environment);
    }
}
