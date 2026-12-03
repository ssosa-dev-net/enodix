//! The computer locking or going to sleep (#96): the one place the shell
//! watches the system for it. On each such event it asks the core's
//! [`VaultLocker::computer_locked`](enodix_core::credentials::VaultLocker::computer_locked),
//! which locks the vault if the user's preference says so, and tells every
//! window when it did. Nothing else happens here.
//!
//! Windows: a hidden window of the app's own, on its own thread, registered
//! for the session's notifications (`WM_WTSSESSION_CHANGE` with
//! `WTS_SESSION_LOCK`) and for suspend (`WM_POWERBROADCAST` with
//! `PBT_APMSUSPEND`). Linux: logind over the system D-Bus, the session's
//! `Lock` signal and the manager's `PrepareForSleep(true)`. Elsewhere
//! (macOS) nothing is watched yet.
//!
//! The tests give the events through [`computer_event`], never the system's.

use enodix_core::credentials::VaultStatus;
use tauri::{Emitter, Manager};

use crate::{AppHandle, VaultLock, VAULT_CHANGED_EVENT};

/// What the system said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComputerEvent {
    /// The user's session locked (the lock screen).
    Locked,
    /// The computer is going to sleep or hibernate.
    Sleeping,
}

/// The computer locked or is going to sleep: the core locks the vault if
/// the preference says so, and every window is told. Whether it locked.
/// Both events mean the same to the vault.
pub(crate) fn computer_event(app: &AppHandle, _event: ComputerEvent) -> bool {
    let Some(lock) = app.try_state::<VaultLock>() else {
        return false;
    };
    let locked = lock.0.computer_locked();
    if locked {
        let _ = app.emit(VAULT_CHANGED_EVENT, VaultStatus::Locked);
    }
    locked
}

/// Starts watching the system for the computer locking or going to sleep,
/// for as long as the app runs. A system that cannot be watched (no logind,
/// no system bus) is written to stderr and left unwatched.
pub(crate) fn watch(app: AppHandle) {
    let notify = move |event: ComputerEvent| {
        computer_event(&app, event);
    };
    if let Err(error) = os::watch(Box::new(notify)) {
        eprintln!("the computer locking or sleeping is not watched: {error}");
    }
}

type Notify = Box<dyn Fn(ComputerEvent) + Send + Sync>;

#[cfg(windows)]
mod os {
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Power::RegisterSuspendResumeNotification;
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
        TranslateMessage, DEVICE_NOTIFY_WINDOW_HANDLE, MSG, PBT_APMSUSPEND, WM_POWERBROADCAST,
        WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_SESSION_LOCK,
    };

    use super::{ComputerEvent, Notify};

    /// Where the window's messages go: one watcher per process.
    static NOTIFY: OnceLock<Notify> = OnceLock::new();

    pub(super) fn watch(notify: Notify) -> Result<(), String> {
        if NOTIFY.set(notify).is_err() {
            return Err("it is watched already".into());
        }
        let (ready, started) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("computer-lock".into())
            .spawn(move || {
                // The window belongs to this thread, which then reads its
                // messages until the app ends.
                let window = match hidden_window() {
                    Ok(window) => window,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                read_messages(window);
            })
            .map_err(|error| error.to_string())?;
        started.recv().map_err(|_| "its thread ended".to_string())?
    }

    /// A top-level window that is never shown (a message-only window does
    /// not get the power broadcasts), registered for the session's lock.
    fn hidden_window() -> Result<HWND, String> {
        let class: Vec<u16> = "EnodixComputerLock\0".encode_utf16().collect();
        // SAFETY: plain Win32 calls with a class name that outlives them
        // and a window procedure that is `extern "system"`.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let mut definition: WNDCLASSW = std::mem::zeroed();
            definition.lpfnWndProc = Some(procedure);
            definition.hInstance = instance;
            definition.lpszClassName = class.as_ptr();
            if RegisterClassW(&definition) == 0 {
                return Err(format!(
                    "its window class was refused ({})",
                    std::io::Error::last_os_error()
                ));
            }
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if window.is_null() {
                return Err(format!(
                    "its window was refused ({})",
                    std::io::Error::last_os_error()
                ));
            }
            if WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) == 0 {
                return Err(format!(
                    "the session's notifications were refused ({})",
                    std::io::Error::last_os_error()
                ));
            }
            // Suspend reaches every top-level window; this asks for it to
            // this one by name too (systems with modern standby).
            RegisterSuspendResumeNotification(window, DEVICE_NOTIFY_WINDOW_HANDLE);
            Ok(window)
        }
    }

    fn read_messages(window: HWND) {
        // SAFETY: a zeroed MSG is valid, and the window is this thread's.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, window, 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let event = match message {
            WM_WTSSESSION_CHANGE if wparam == WTS_SESSION_LOCK as WPARAM => {
                Some(ComputerEvent::Locked)
            }
            WM_POWERBROADCAST if wparam == PBT_APMSUSPEND as WPARAM => {
                Some(ComputerEvent::Sleeping)
            }
            _ => None,
        };
        if let (Some(event), Some(notify)) = (event, NOTIFY.get()) {
            notify(event);
        }
        // SAFETY: the default handling of the window's own message.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::sync::Arc;

    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::OwnedObjectPath;

    use super::{ComputerEvent, Notify};

    const LOGIND: &str = "org.freedesktop.login1";
    const MANAGER_PATH: &str = "/org/freedesktop/login1";
    const MANAGER: &str = "org.freedesktop.login1.Manager";
    const SESSION: &str = "org.freedesktop.login1.Session";

    pub(super) fn watch(notify: Notify) -> Result<(), String> {
        let notify: Arc<Notify> = Arc::new(notify);
        let bus = Connection::system().map_err(|error| format!("no system bus ({error})"))?;
        let manager = Proxy::new(&bus, LOGIND, MANAGER_PATH, MANAGER)
            .map_err(|error| format!("no logind ({error})"))?;
        let sleeping = manager
            .receive_signal("PrepareForSleep")
            .map_err(|error| format!("logind's sleep signal ({error})"))?;
        let session = own_session(&manager);
        let told = notify.clone();
        std::thread::Builder::new()
            .name("computer-sleep".into())
            .spawn(move || {
                for signal in sleeping {
                    // `true` before sleep, `false` after waking.
                    if signal.body().deserialize::<bool>().unwrap_or(false) {
                        told(ComputerEvent::Sleeping);
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        let Some(path) = session else {
            return Err("only sleep is watched: this process is in no logind session".into());
        };
        let locking = Proxy::new(&bus, LOGIND, path, SESSION)
            .and_then(|session| session.receive_signal("Lock"))
            .map_err(|error| format!("only sleep is watched: the session's lock ({error})"))?;
        std::thread::Builder::new()
            .name("computer-lock".into())
            .spawn(move || {
                for _ in locking {
                    notify(ComputerEvent::Locked);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    /// The logind session this process runs in: its own, else the user's
    /// display session (`auto`), as a desktop app started from a service
    /// has none of its own.
    fn own_session(manager: &Proxy<'_>) -> Option<OwnedObjectPath> {
        manager
            .call("GetSessionByPID", &(std::process::id()))
            .or_else(|_| manager.call("GetSession", &("auto")))
            .ok()
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    use super::Notify;

    pub(super) fn watch(_notify: Notify) -> Result<(), String> {
        Err("not on this system yet".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    /// The hidden window is made and registered for the session's and the
    /// power notifications. No event is given: the system's are not
    /// tests' (`tests/vault_lock.rs` gives its own through
    /// `computer_event`).
    #[test]
    fn the_system_takes_the_hidden_windows_registration() {
        super::os::watch(Box::new(|_| {})).expect("the window is registered");
    }
}
