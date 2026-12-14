//! Who is at this computer (#153, #363): the operating system account the
//! app runs as and the computer's name, for a log's header, a kept run and
//! the day's activity.
//!
//! Both are asked of the system: the account of the process's user id on
//! Unix, of the process's token on Windows (`DOMAIN\user`); the computer's
//! own name. Only when the system does not say are the environment
//! variables used (`USERNAME`, `USER`, `LOGNAME`; `COMPUTERNAME`,
//! `HOSTNAME`), which anyone starting the app can set; a user name taken
//! from them is marked as such ([`Machine::user_from_environment`]).

use std::fs;

/// The operating system user and the computer's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Machine {
    pub(crate) user: String,
    pub(crate) computer: String,
    /// The system did not say who the user is: `user` is what the
    /// environment says (or "unknown").
    pub(crate) user_from_environment: bool,
}

/// This computer's, looked up once.
pub(crate) fn this_machine() -> &'static Machine {
    static MACHINE: std::sync::OnceLock<Machine> = std::sync::OnceLock::new();
    MACHINE.get_or_init(|| {
        resolve(
            system_user(),
            system_computer(),
            |name| std::env::var(name).ok(),
            |file| fs::read_to_string(file).ok(),
        )
    })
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
fn system_user() -> Option<String> {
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
    use windows_sys::Win32::System::SystemInformation::{ComputerNameNetBIOS, GetComputerNameExW};
    let mut buffer = vec![0u16; 256];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer holds `length` characters.
    if unsafe { GetComputerNameExW(ComputerNameNetBIOS, buffer.as_mut_ptr(), &mut length) } == 0 {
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
