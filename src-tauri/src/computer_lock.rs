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
//! What is watched is never a guess (#355): every change of it is a
//! [`WatchStatus`], kept in [`ComputerWatch`] and sent to every window
//! ([`COMPUTER_WATCH_EVENT`]), so that the Security preferences say beside
//! the option when it cannot act and offer the idle lock instead. A
//! watcher that cannot start keeps trying from the start
//! ([`keep_listening`]); Windows keeps asking for the session's
//! notifications as long as they are refused.
//!
//! The tests give the events through [`computer_event`], never the
//! system's; what each system message means is decided by small functions
//! they check too ([`session_properties_event`], `os::event_of`).

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use enodix_core::credentials::VaultStatus;
use serde::Serialize;
use tauri::{Emitter, Manager};

use crate::{AppHandle, VaultLock, VAULT_CHANGED_EVENT};

/// Sent to every window when what is watched changes, with the
/// [`WatchStatus`].
pub(crate) const COMPUTER_WATCH_EVENT: &str = "computer-watch-changed";

/// What of the computer is watched now, and why not the rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WatchStatus {
    /// The session locking is heard.
    pub locking: bool,
    /// The computer going to sleep is heard.
    pub sleeping: bool,
    /// Why something is not heard, said to the user.
    pub problem: Option<String>,
}

impl WatchStatus {
    /// Both heard.
    pub(crate) fn watching() -> Self {
        Self {
            locking: true,
            sleeping: true,
            problem: None,
        }
    }

    /// Nothing heard, for `problem`.
    pub(crate) fn not_watched(problem: impl Into<String>) -> Self {
        Self {
            locking: false,
            sleeping: false,
            problem: Some(problem.into()),
        }
    }

    /// Sleep heard, not the session locking, for `problem`.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    pub(crate) fn only_sleep(problem: impl Into<String>) -> Self {
        Self {
            locking: false,
            sleeping: true,
            problem: Some(problem.into()),
        }
    }
}

/// The app's [`WatchStatus`] (managed state).
pub(crate) struct ComputerWatch(pub Mutex<WatchStatus>);

impl ComputerWatch {
    pub(crate) fn now(&self) -> WatchStatus {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Where a watcher says what it watches.
pub(crate) type Report = Arc<dyn Fn(WatchStatus) + Send + Sync>;

/// Keeps `status` as what is watched and tells every window, if it
/// changed (and the standard error).
fn report(app: &AppHandle, status: WatchStatus) {
    let Some(watch) = app.try_state::<ComputerWatch>() else {
        return;
    };
    let changed = {
        let mut now = watch.0.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = *now != status;
        *now = status.clone();
        changed
    };
    if changed {
        match &status.problem {
            Some(problem) => eprintln!("the computer locking or sleeping: {problem}"),
            None => eprintln!("the computer locking and sleeping are watched"),
        }
        let _ = app.emit(COMPUTER_WATCH_EVENT, status);
    }
}

/// How long to wait before trying to listen again.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const LISTEN_AGAIN: Duration = Duration::from_secs(5);

/// Listens with `listen` for as long as the app runs, on the calling
/// thread: until it works (each failure reported as not watched, tried
/// again after `wait`), then again each time what it set up ends (its
/// receiver hears a message or is dropped). `listen` says what it watches
/// once it works.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn keep_listening(
    mut listen: impl FnMut() -> Result<(WatchStatus, Receiver<()>), String>,
    report: &Report,
    wait: Duration,
) -> ! {
    loop {
        match listen() {
            Ok((status, ended)) => {
                report(status);
                let _ = ended.recv();
                report(WatchStatus::not_watched(
                    "the system bus connection ended: listening again",
                ));
            }
            Err(problem) => report(WatchStatus::not_watched(format!(
                "not watched ({problem}): trying again every {} s",
                wait.as_secs().max(1)
            ))),
        }
        std::thread::sleep(wait);
    }
}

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
/// for as long as the app runs. What is watched, and why not the rest, is
/// reported ([`ComputerWatch`], [`COMPUTER_WATCH_EVENT`]) as it changes.
pub(crate) fn watch(app: AppHandle) {
    let told = app.clone();
    let reporter: Report = Arc::new(move |status| report(&told, status));
    let notify = move |event: ComputerEvent| {
        computer_event(&app, event);
    };
    os::watch(Box::new(notify), reporter);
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

    use super::{ComputerEvent, Notify, Report, WatchStatus};

    /// Where the window's messages go: one watcher per process.
    static NOTIFY: OnceLock<Notify> = OnceLock::new();
    /// Where what is watched is said.
    static REPORT: OnceLock<Report> = OnceLock::new();

    /// The session's notifications can be refused for a while after the
    /// user logs in (an app started at login can come before Terminal
    /// Services, `RPC_S_INVALID_BINDING`): asked again on this timer, every
    /// `RETRY_EVERY_MS` for `QUICK_RETRIES` times, then every
    /// `RETRY_SLOWLY_MS` for as long as they are refused (#355). Suspend
    /// is heard meanwhile.
    const RETRY_TIMER: usize = 1;
    const RETRY_EVERY_MS: u32 = 2_000;
    const QUICK_RETRIES: u32 = 60;
    const RETRY_SLOWLY_MS: u32 = 30_000;
    static TRIES: AtomicU32 = AtomicU32::new(0);

    fn tell(status: WatchStatus) {
        if let Some(report) = REPORT.get() {
            report(status);
        }
    }

    pub(super) fn watch(notify: Notify, report: Report) {
        if NOTIFY.set(notify).is_err() || REPORT.set(report.clone()).is_err() {
            report(WatchStatus::not_watched("it is watched already"));
            return;
        }
        let started = std::thread::Builder::new()
            .name("computer-lock".into())
            .spawn(move || {
                // The window belongs to this thread, which then reads its
                // messages until the app ends.
                match hidden_window() {
                    Ok(_) => read_messages(),
                    Err(error) => tell(WatchStatus::not_watched(format!("not watched: {error}"))),
                }
            });
        if let Err(error) = started {
            tell(WatchStatus::not_watched(format!(
                "not watched: its thread did not start ({error})"
            )));
        }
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
            if register_session(window) {
                tell(WatchStatus::watching());
            } else {
                tell(WatchStatus::only_sleep(format!(
                    "the computer locking is not heard yet, only sleep: Windows refused its \
                     notifications ({}); asked again every {} s",
                    std::io::Error::last_os_error(),
                    RETRY_EVERY_MS / 1000
                )));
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

    /// The retry timer went off: asks again, and stops once it is taken;
    /// after the quick tries it goes on slowly, never giving up.
    fn retry_session(window: HWND) {
        let tries = TRIES.fetch_add(1, Ordering::Relaxed) + 1;
        if register_session(window) {
            // SAFETY: the timer is this window's.
            unsafe { KillTimer(window, RETRY_TIMER) };
            tell(WatchStatus::watching());
        } else if tries == QUICK_RETRIES {
            // SAFETY: the same timer, set again at the slower pace.
            unsafe { SetTimer(window, RETRY_TIMER, RETRY_SLOWLY_MS, None) };
            tell(WatchStatus::only_sleep(format!(
                "the computer locking is not heard, only sleep: Windows refused its \
                 notifications {tries} times ({}); asked again every {} s",
                std::io::Error::last_os_error(),
                RETRY_SLOWLY_MS / 1000
            )));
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

    use futures_util::StreamExt;
    use zbus::proxy::{Builder, CacheProperties, SignalStream};
    use zbus::{Connection, Message, OwnedObjectPath, OwnedVariant, Proxy};
    use zruntime::block_on;

    use super::{
        keep_listening, session_properties_event, ComputerEvent, Notify, Report, WatchStatus,
        LISTEN_AGAIN, LOGIND_SESSION,
    };

    const LOGIND: &str = "org.freedesktop.login1";
    const MANAGER_PATH: &str = "/org/freedesktop/login1";
    const MANAGER: &str = "org.freedesktop.login1.Manager";
    const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
    const LOCKED_HINT: &str = "LockedHint";

    /// Listens on a thread of its own, from the first try on: no system
    /// bus or logind at start (a sandbox, an early autostart) is tried
    /// again every few seconds, as a connection that ends is (#355).
    pub(super) fn watch(notify: Notify, report: Report) {
        let notify: Arc<Notify> = Arc::new(notify);
        let told = report.clone();
        let started = std::thread::Builder::new()
            .name("computer-watch".into())
            .spawn(move || keep_listening(|| listen(&notify), &told, LISTEN_AGAIN));
        if let Err(error) = started {
            report(WatchStatus::not_watched(format!(
                "not watched: its thread did not start ({error})"
            )));
        }
    }

    /// Connects and listens, each stream on its own thread. Where the
    /// end of any stream is told. Every subscription is made before any
    /// thread starts: one refused leaves nothing running (the caller tries
    /// again every few seconds).
    fn listen(notify: &Arc<Notify>) -> Result<(WatchStatus, Receiver<()>), String> {
        let bus =
            block_on(Connection::system()).map_err(|error| format!("no system bus ({error})"))?;
        let manager = block_on(Proxy::new(&bus, LOGIND, MANAGER_PATH, MANAGER))
            .map_err(|error| format!("no logind ({error})"))?;
        let sleeping = block_on(manager.receive_signal("PrepareForSleep"))
            .map_err(|error| format!("logind's sleep signal ({error})"))?;
        let session = own_session(&manager)
            .map(|path| session_streams(&bus, path))
            .transpose()?;
        let (ends, ended) = mpsc::channel();
        let told = notify.clone();
        on_thread("computer-sleep", ends.clone(), move || {
            for signal in signals(sleeping) {
                // `true` before sleep, `false` after waking.
                if signal.body().deserialize::<bool>().unwrap_or(false) {
                    told(ComputerEvent::Sleeping);
                }
            }
        })?;
        let Some((session, locking, changes)) = session else {
            return Ok((
                WatchStatus::only_sleep(
                    "the computer locking is not heard, only sleep: this app runs in no logind session",
                ),
                ended,
            ));
        };
        let told = notify.clone();
        on_thread("computer-lock", ends.clone(), move || {
            for _ in signals(locking) {
                told(ComputerEvent::Locked);
            }
        })?;
        let told = notify.clone();
        on_thread("computer-locked-hint", ends, move || {
            for signal in signals(changes) {
                let Ok((interface, changed, invalidated)) =
                    signal
                        .body()
                        .deserialize::<(String, HashMap<String, OwnedVariant>, Vec<String>)>()
                else {
                    continue;
                };
                let hint = match changed.get(LOCKED_HINT) {
                    Some(value) => bool::try_from(value).ok(),
                    // Only said to have changed: read it (never a cached
                    // value: the proxy caches nothing).
                    None if invalidated.iter().any(|name| name == LOCKED_HINT) => {
                        block_on(session.get_property::<bool>(LOCKED_HINT)).ok()
                    }
                    None => None,
                };
                if let Some(event) = session_properties_event(&interface, hint) {
                    told(event);
                }
            }
        })?;
        Ok((WatchStatus::watching(), ended))
    }

    /// The messages of `stream`, each waited for on the calling thread, until
    /// the connection ends. What is done with one runs outside the wait: it
    /// may wait on D-Bus itself (the keychain), which must not be nested.
    fn signals(mut stream: SignalStream<'static>) -> impl Iterator<Item = Message> {
        std::iter::from_fn(move || block_on(stream.next()))
    }

    /// The session at `path` (a proxy that caches no property), its `Lock`
    /// signals and its `PropertiesChanged` of the session interface.
    fn session_streams(
        bus: &Connection,
        path: OwnedObjectPath,
    ) -> Result<(Proxy<'static>, SignalStream<'static>, SignalStream<'static>), String> {
        let session = Builder::<Proxy<'static>>::new(bus)
            .destination(LOGIND)
            .path(path.clone())
            .interface(LOGIND_SESSION)
            .cache_properties(CacheProperties::No)
            .build();
        let session = block_on(session).map_err(|error| format!("the session ({error})"))?;
        let locking = block_on(session.receive_signal("Lock"))
            .map_err(|error| format!("the session's lock ({error})"))?;
        let changes = async {
            let properties = Proxy::new(bus, LOGIND, path, PROPERTIES).await?;
            properties
                .receive_signal_with_args("PropertiesChanged", &[(0, LOGIND_SESSION)])
                .await
        };
        let changes =
            block_on(changes).map_err(|error| format!("the session's properties ({error})"))?;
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
        block_on(manager.call("GetSessionByPID", &(std::process::id())))
            .or_else(|_| block_on(manager.call("GetSession", &("auto"))))
            .ok()
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    use super::{Notify, Report, WatchStatus};

    pub(super) fn watch(_notify: Notify, report: Report) {
        report(WatchStatus::not_watched(
            "the computer locking and sleeping are not watched on this system yet",
        ));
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
        let (told, heard) = std::sync::mpsc::channel();
        let told = std::sync::Mutex::new(told);
        super::os::watch(
            Box::new(|_| {}),
            std::sync::Arc::new(move |status| {
                let _ = told.lock().unwrap().send(status);
            }),
        );
        let status = heard
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the watcher says what it watches");
        assert!(status.sleeping, "{status:?}");
    }

    /// A watcher whose first subscription fails (no system bus yet) says
    /// so, tries again from the start, and says when it watches (#355);
    /// what it set up ending is said and tried again too.
    #[test]
    fn a_watcher_whose_first_subscription_fails_tries_again_and_says_so() {
        use super::{keep_listening, Report, WatchStatus};
        use std::sync::mpsc;
        use std::time::Duration;

        let (told, heard) = mpsc::channel::<WatchStatus>();
        let told = std::sync::Mutex::new(told);
        let report: Report = std::sync::Arc::new(move |status| {
            let _ = told.lock().unwrap().send(status);
        });
        let (end, ends) = mpsc::channel::<mpsc::Sender<()>>();
        std::thread::spawn(move || {
            let mut tries = 0;
            keep_listening(
                move || {
                    tries += 1;
                    if tries == 1 {
                        return Err("no system bus".into());
                    }
                    let (ending, ended) = mpsc::channel();
                    end.send(ending).unwrap();
                    Ok((WatchStatus::watching(), ended))
                },
                &report,
                Duration::from_millis(10),
            )
        });
        let next = || heard.recv_timeout(Duration::from_secs(10)).unwrap();
        let first = next();
        assert!(!first.locking && !first.sleeping, "{first:?}");
        assert!(
            first.problem.as_deref().unwrap().contains("no system bus"),
            "{first:?}"
        );
        assert_eq!(next(), WatchStatus::watching());
        // The connection ends: not watched, then watched again.
        drop(ends.recv_timeout(Duration::from_secs(10)).unwrap());
        assert!(!next().locking);
        assert_eq!(next(), WatchStatus::watching());
    }
}
