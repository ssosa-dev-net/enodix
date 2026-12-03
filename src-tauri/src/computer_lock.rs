//! The computer locking or going to sleep (#96): the one place the shell
//! watches the system for it. On each such event it asks the core's
//! [`VaultLocker::computer_locked`](enodix_core::credentials::VaultLocker::computer_locked),
//! which locks the vault if the user's preference says so, and tells every
//! window when it did. Nothing else happens here.
//!
//! Windows: a hidden window of the app's own, on its own thread, registered
//! for the session's notifications (`WM_WTSSESSION_CHANGE`: the session
//! locked, or its console or remote connection was taken away) and for
//! suspend (`WM_POWERBROADCAST` with `PBT_APMSUSPEND`). Linux: logind over
//! the system D-Bus: the session's `LockedHint` becoming true (GNOME and
//! KDE lock the screen themselves and set it), its `Lock` signal (`loginctl
//! lock-session`, lockers that follow it), and the manager's
//! `PrepareForSleep(true)`. Elsewhere (macOS) nothing is watched yet.
//!
//! The tests give the events through [`computer_event`], never the
//! system's; what each system message means is decided by small functions
//! they check too ([`session_properties_event`], `os::event_of`).

use enodix_core::credentials::VaultStatus;
use tauri::{Emitter, Manager};

use crate::{AppHandle, VaultLock, VAULT_CHANGED_EVENT};

/// What the system said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComputerEvent {
    /// The user's session locked (the lock screen), or its connection was
    /// taken away (switched user, remote session disconnected).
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

/// logind's session interface, whose `LockedHint` says the screen is locked.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const LOGIND_SESSION: &str = "org.freedesktop.login1.Session";

/// What a logind `PropertiesChanged` of `interface` means, given the
/// `LockedHint` it carries (or read back when it was only invalidated):
/// locked when it became true. Its becoming false (unlocked) means
/// nothing to the vault.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn session_properties_event(
    interface: &str,
    locked_hint: Option<bool>,
) -> Option<ComputerEvent> {
    (interface == LOGIND_SESSION && locked_hint == Some(true)).then_some(ComputerEvent::Locked)
}

/// Starts watching the system for the computer locking or going to sleep,
/// for as long as the app runs. What cannot be watched (no logind, no
/// system bus) is written to stderr.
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
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Power::RegisterSuspendResumeNotification;
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, RegisterClassW,
        SetTimer, TranslateMessage, DEVICE_NOTIFY_WINDOW_HANDLE, MSG, PBT_APMSUSPEND,
        WM_POWERBROADCAST, WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_CONSOLE_DISCONNECT,
        WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK,
    };

    use super::{ComputerEvent, Notify};

    /// Where the window's messages go: one watcher per process.
    static NOTIFY: OnceLock<Notify> = OnceLock::new();

    /// The session's notifications can be refused for a while after the
    /// user logs in (an app started at login can come before Terminal
    /// Services, `RPC_S_INVALID_BINDING`): asked again on this timer, every
    /// `RETRY_EVERY_MS`, up to `RETRIES` times. Suspend is heard meanwhile.
    const RETRY_TIMER: usize = 1;
    const RETRY_EVERY_MS: u32 = 2_000;
    const RETRIES: u32 = 60;
    static TRIES: AtomicU32 = AtomicU32::new(0);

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
                if let Err(error) = hidden_window() {
                    let _ = ready.send(Err(error));
                    return;
                }
                let _ = ready.send(Ok(()));
                read_messages();
            })
            .map_err(|error| error.to_string())?;
        started.recv().map_err(|_| "its thread ended".to_string())?
    }

    /// What the window's `message` with `wparam` means.
    pub(super) fn event_of(message: u32, wparam: WPARAM) -> Option<ComputerEvent> {
        let code = u32::try_from(wparam).ok()?;
        match message {
            WM_WTSSESSION_CHANGE
                if matches!(
                    code,
                    WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT
                ) =>
            {
                Some(ComputerEvent::Locked)
            }
            WM_POWERBROADCAST if code == PBT_APMSUSPEND => Some(ComputerEvent::Sleeping),
            _ => None,
        }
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
            // Suspend reaches every top-level window; this asks for it to
            // this one by name too (systems with modern standby).
            if RegisterSuspendResumeNotification(window, DEVICE_NOTIFY_WINDOW_HANDLE) == 0 {
                eprintln!(
                    "the computer going to sleep is heard only as a broadcast: its \
                     notification was refused ({})",
                    std::io::Error::last_os_error()
                );
            }
            if !register_session(window) {
                eprintln!(
                    "the computer locking is not heard yet ({}): asked again every {} s",
                    std::io::Error::last_os_error(),
                    RETRY_EVERY_MS / 1000
                );
                SetTimer(window, RETRY_TIMER, RETRY_EVERY_MS, None);
            }
            Ok(window)
        }
    }

    /// Asks for the session's notifications to `window`.
    fn register_session(window: HWND) -> bool {
        // SAFETY: the window is this thread's and alive.
        unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) != 0 }
    }

    /// The retry timer went off: asks again, and stops once it is taken or
    /// after the last try (the window stays, for suspend).
    fn retry_session(window: HWND) {
        let tries = TRIES.fetch_add(1, Ordering::Relaxed) + 1;
        let taken = register_session(window);
        if taken || tries >= RETRIES {
            // SAFETY: the timer is this window's.
            unsafe { KillTimer(window, RETRY_TIMER) };
            if taken {
                eprintln!("the computer locking is heard now");
            } else {
                eprintln!(
                    "the computer locking is not heard: its notifications were refused \
                     {tries} times ({}); only sleep is",
                    std::io::Error::last_os_error()
                );
            }
        }
    }

    fn read_messages() {
        // SAFETY: a zeroed MSG is valid. Every message of this thread (its
        // window's and the thread's own) is read until the app ends.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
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
        // A panic must not unwind into Windows.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if message == WM_TIMER && wparam == RETRY_TIMER {
                retry_session(window);
            } else if let (Some(event), Some(notify)) = (event_of(message, wparam), NOTIFY.get()) {
                notify(event);
            }
        }));
        // SAFETY: the default handling of the window's own message.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::collections::HashMap;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::Arc;
    use std::time::Duration;

    use zbus::blocking::proxy::{Builder, SignalIterator};
    use zbus::blocking::{Connection, Proxy};
    use zbus::proxy::CacheProperties;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};

    use super::{session_properties_event, ComputerEvent, Notify, LOGIND_SESSION};

    const LOGIND: &str = "org.freedesktop.login1";
    const MANAGER_PATH: &str = "/org/freedesktop/login1";
    const MANAGER: &str = "org.freedesktop.login1.Manager";
    const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
    const LOCKED_HINT: &str = "LockedHint";
    /// How long to wait before listening again after the bus went away.
    const LISTEN_AGAIN: Duration = Duration::from_secs(5);

    /// The first time is tried at once, and its failure returned; after
    /// that, a connection that ends (the system bus restarted) is listened
    /// to again, each change written to stderr.
    pub(super) fn watch(notify: Notify) -> Result<(), String> {
        let notify: Arc<Notify> = Arc::new(notify);
        let mut ended = listen(&notify)?;
        std::thread::Builder::new()
            .name("computer-watch".into())
            .spawn(move || loop {
                // Every listening thread sends once as its stream ends (and
                // the sender drops): the connection is gone.
                let _ = ended.recv();
                eprintln!(
                    "the system bus connection ended: the computer locking or sleeping is \
                     not watched until it is back"
                );
                ended = loop {
                    std::thread::sleep(LISTEN_AGAIN);
                    if let Ok(again) = listen(&notify) {
                        eprintln!("the computer locking or sleeping is watched again");
                        break again;
                    }
                };
            })
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Connects and listens, each stream on its own thread. Where the
    /// end of any stream is told. Every subscription is made before any
    /// thread starts: one refused leaves nothing running (the caller tries
    /// again every few seconds).
    fn listen(notify: &Arc<Notify>) -> Result<Receiver<()>, String> {
        let bus = Connection::system().map_err(|error| format!("no system bus ({error})"))?;
        let manager = Proxy::new(&bus, LOGIND, MANAGER_PATH, MANAGER)
            .map_err(|error| format!("no logind ({error})"))?;
        let sleeping = manager
            .receive_signal("PrepareForSleep")
            .map_err(|error| format!("logind's sleep signal ({error})"))?;
        let session = match own_session(&manager) {
            Some(path) => Some(session_streams(&bus, path)?),
            None => {
                eprintln!(
                    "the computer locking is not watched, only sleep: this process is in no                      logind session"
                );
                None
            }
        };
        let (ends, ended) = mpsc::channel();
        let told = notify.clone();
        on_thread("computer-sleep", ends.clone(), move || {
            for signal in sleeping {
                // `true` before sleep, `false` after waking.
                if signal.body().deserialize::<bool>().unwrap_or(false) {
                    told(ComputerEvent::Sleeping);
                }
            }
        })?;
        let Some((session, locking, changes)) = session else {
            return Ok(ended);
        };
        let told = notify.clone();
        on_thread("computer-lock", ends.clone(), move || {
            for _ in locking {
                told(ComputerEvent::Locked);
            }
        })?;
        let told = notify.clone();
        on_thread("computer-locked-hint", ends, move || {
            for signal in changes {
                let Ok((interface, changed, invalidated)) =
                    signal
                        .body()
                        .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                else {
                    continue;
                };
                let hint = match changed.get(LOCKED_HINT) {
                    Some(value) => bool::try_from(value).ok(),
                    // Only said to have changed: read it (never a cached
                    // value: the proxy caches nothing).
                    None if invalidated.iter().any(|name| name == LOCKED_HINT) => {
                        session.get_property::<bool>(LOCKED_HINT).ok()
                    }
                    None => None,
                };
                if let Some(event) = session_properties_event(&interface, hint) {
                    told(event);
                }
            }
        })?;
        Ok(ended)
    }

    /// The session at `path` (a proxy that caches no property), its `Lock`
    /// signals and its `PropertiesChanged` of the session interface.
    fn session_streams(
        bus: &Connection,
        path: OwnedObjectPath,
    ) -> Result<
        (
            Proxy<'static>,
            SignalIterator<'static>,
            SignalIterator<'static>,
        ),
        String,
    > {
        let session = Builder::<Proxy<'static>>::new(bus)
            .destination(LOGIND)
            .and_then(|builder| builder.path(path.clone()))
            .and_then(|builder| builder.interface(LOGIND_SESSION))
            .and_then(|builder| builder.cache_properties(CacheProperties::No).build())
            .map_err(|error| format!("the session ({error})"))?;
        let locking = session
            .receive_signal("Lock")
            .map_err(|error| format!("the session's lock ({error})"))?;
        let changes = Proxy::new(bus, LOGIND, path, PROPERTIES)
            .and_then(|properties| {
                properties.receive_signal_with_args("PropertiesChanged", &[(0, LOGIND_SESSION)])
            })
            .map_err(|error| format!("the session's properties ({error})"))?;
        Ok((session, locking, changes))
    }

    /// Runs `listening` on a thread named `name`, telling `ends` when it
    /// returns.
    fn on_thread(
        name: &str,
        ends: Sender<()>,
        listening: impl FnOnce() + Send + 'static,
    ) -> Result<(), String> {
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                listening();
                let _ = ends.send(());
            })
            .map(drop)
            .map_err(|error| error.to_string())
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

#[cfg(test)]
mod tests {
    use super::{session_properties_event, ComputerEvent, LOGIND_SESSION};

    /// GNOME and KDE lock the screen themselves and only set the session's
    /// `LockedHint`: its becoming true is a lock, its becoming false and
    /// other interfaces are nothing.
    #[test]
    fn the_session_s_locked_hint_becoming_true_is_a_lock() {
        assert_eq!(
            session_properties_event(LOGIND_SESSION, Some(true)),
            Some(ComputerEvent::Locked)
        );
        assert_eq!(session_properties_event(LOGIND_SESSION, Some(false)), None);
        assert_eq!(session_properties_event(LOGIND_SESSION, None), None);
        assert_eq!(
            session_properties_event("org.freedesktop.login1.User", Some(true)),
            None
        );
    }

    /// What each window message means: the session locked or its
    /// connection taken away is a lock, suspend is sleep, the rest (an
    /// unlock, resuming, a logon) nothing.
    #[cfg(windows)]
    #[test]
    fn the_window_s_messages_mean_a_lock_or_sleep() {
        use super::os::event_of;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE,
            WTS_CONSOLE_DISCONNECT, WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK, WTS_SESSION_LOGON,
            WTS_SESSION_UNLOCK,
        };
        let event = |message, code: u32| event_of(message, code as usize);
        for locked in [
            WTS_SESSION_LOCK,
            WTS_CONSOLE_DISCONNECT,
            WTS_REMOTE_DISCONNECT,
        ] {
            assert_eq!(
                event(WM_WTSSESSION_CHANGE, locked),
                Some(ComputerEvent::Locked)
            );
        }
        for nothing in [WTS_SESSION_UNLOCK, WTS_SESSION_LOGON] {
            assert_eq!(event(WM_WTSSESSION_CHANGE, nothing), None);
        }
        assert_eq!(
            event(WM_POWERBROADCAST, PBT_APMSUSPEND),
            Some(ComputerEvent::Sleeping)
        );
        assert_eq!(event(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC), None);
        // The same codes under another message are nothing.
        assert_eq!(event(WM_POWERBROADCAST, WTS_SESSION_LOCK), None);
    }

    /// The hidden window is made and registered for the session's and the
    /// power notifications. No event is given: the system's are not
    /// tests' (`tests/vault_lock.rs` gives its own through
    /// `computer_event`).
    #[cfg(windows)]
    #[test]
    fn the_system_takes_the_hidden_windows_registration() {
        super::os::watch(Box::new(|_| {})).expect("the window is registered");
    }
}
