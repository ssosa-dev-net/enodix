//! Asks a security key through Windows' own dialog (#124): `webauthn.dll`,
//! which every program may use, where talking to the key directly needs an
//! administrator. Windows says what it waits for, asks for the PIN (the app
//! never sees it) and offers Cancel, in a window over the app's.
//!
//! As Win32-OpenSSH does (through libfido2's `winhello.c`), the "client
//! data" given is the SSH message itself: Windows hashes it with SHA-256
//! and the security key signs that hash, which is what an `sk-*` signature
//! is over. `webauthn.dll` is loaded when it is first needed: it is not on
//! every Windows the app runs on.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::core::{w, BOOL, GUID, HRESULT, PCSTR, PCWSTR};
use windows_sys::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_TIMEOUT, HWND, LPARAM, NTE_DEVICE_NOT_FOUND, NTE_NOT_FOUND,
    NTE_USER_CANCELLED, RECT,
};
use windows_sys::Win32::Networking::WindowsWebServices::{
    WEBAUTHN_ASSERTION, WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY,
    WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS,
    WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_3, WEBAUTHN_CLIENT_DATA,
    WEBAUTHN_CLIENT_DATA_CURRENT_VERSION, WEBAUTHN_CREDENTIAL, WEBAUTHN_CREDENTIALS,
    WEBAUTHN_CREDENTIAL_CURRENT_VERSION, WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
    WEBAUTHN_HASH_ALGORITHM_SHA_256, WEBAUTHN_USER_VERIFICATION_REQUIREMENT_DISCOURAGED,
    WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_TOOLWINDOW,
};

use russh::keys::ssh_key::Signature;

use super::{
    answer, parts, Authenticator, SecurityKeyFailure, SecurityKeyRequest, Signing,
    NEEDS_VERIFICATION,
};

type GetAssertion = unsafe extern "system" fn(
    HWND,
    PCWSTR,
    *const WEBAUTHN_CLIENT_DATA,
    *const WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS,
    *mut *mut WEBAUTHN_ASSERTION,
) -> HRESULT;
type FreeAssertion = unsafe extern "system" fn(*const WEBAUTHN_ASSERTION);
type GetCancellationId = unsafe extern "system" fn(*mut GUID) -> HRESULT;
type CancelOperation = unsafe extern "system" fn(*const GUID) -> HRESULT;
type GetErrorName = unsafe extern "system" fn(HRESULT) -> PCWSTR;

/// The functions of `webauthn.dll`, which stays loaded.
struct WebAuthn {
    get_assertion: GetAssertion,
    free_assertion: FreeAssertion,
    get_cancellation_id: GetCancellationId,
    cancel: CancelOperation,
    error_name: GetErrorName,
}

/// `webauthn.dll`; `None` where Windows has none (before Windows 10
/// version 1903).
fn webauthn() -> Option<&'static WebAuthn> {
    static LOADED: OnceLock<Option<WebAuthn>> = OnceLock::new();
    LOADED.get_or_init(load).as_ref()
}

fn load() -> Option<WebAuthn> {
    // SAFETY: a system library by its name, from the system folder only.
    let library = unsafe {
        LoadLibraryExW(
            w!("webauthn.dll"),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if library.is_null() {
        return None;
    }
    let find = |name: &'static std::ffi::CStr| {
        // SAFETY: the library is loaded and never freed; the name ends in
        // a NUL.
        unsafe { GetProcAddress(library, name.as_ptr() as PCSTR) }
    };
    // SAFETY: each function has the type `webauthn.h` gives it (checked
    // against `windows-sys`, which would link the library at start).
    unsafe {
        Some(WebAuthn {
            get_assertion: std::mem::transmute::<unsafe extern "system" fn() -> isize, GetAssertion>(
                find(c"WebAuthNAuthenticatorGetAssertion")?,
            ),
            free_assertion: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                FreeAssertion,
            >(find(c"WebAuthNFreeAssertion")?),
            get_cancellation_id: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                GetCancellationId,
            >(find(c"WebAuthNGetCancellationId")?),
            cancel: std::mem::transmute::<unsafe extern "system" fn() -> isize, CancelOperation>(
                find(c"WebAuthNCancelCurrentOperation")?,
            ),
            error_name: std::mem::transmute::<unsafe extern "system" fn() -> isize, GetErrorName>(
                find(c"WebAuthNGetErrorName")?,
            ),
        })
    }
}

/// Windows' security key dialog.
pub(super) struct WindowsDialog;

impl Authenticator for WindowsDialog {
    fn sign(&self, request: SecurityKeyRequest) -> Signing {
        Box::pin(async move {
            let webauthn = webauthn().ok_or_else(|| {
                SecurityKeyFailure::Unavailable(
                    "this Windows has no security key support for programs (Windows 10 version \
                     1903 or newer has)"
                        .into(),
                )
            })?;
            let mut id = GUID::from_u128(0);
            // SAFETY: writes one GUID.
            let result = unsafe { (webauthn.get_cancellation_id)(&mut id) };
            if result < 0 {
                return Err(failure(webauthn, result));
            }
            let done = Arc::new(AtomicBool::new(false));
            let giving_up = GiveUp {
                webauthn,
                id,
                done: Arc::clone(&done),
            };
            let (answer, answered) = tokio::sync::oneshot::channel();
            // A thread of its own: the call returns once its window has
            // closed. The request (and with it the turn) lives until then.
            std::thread::Builder::new()
                .name("security-key".into())
                .spawn(move || {
                    let outcome = ask(webauthn, &request, id);
                    done.store(true, Ordering::SeqCst);
                    drop(request);
                    let _ = answer.send(outcome);
                })
                .map_err(|error| SecurityKeyFailure::Failed(error.to_string()))?;
            let outcome = answered.await.unwrap_or_else(|_| {
                Err(SecurityKeyFailure::Failed(
                    "the request to Windows ended without an answer".into(),
                ))
            });
            drop(giving_up);
            outcome
        })
    }
}

/// Closes Windows' window when the request is given up.
struct GiveUp {
    webauthn: &'static WebAuthn,
    id: GUID,
    done: Arc<AtomicBool>,
}

impl Drop for GiveUp {
    fn drop(&mut self) {
        if self.done.load(Ordering::SeqCst) {
            return;
        }
        let (webauthn, id, done) = (self.webauthn, self.id, Arc::clone(&self.done));
        // Again until the call has returned: a cancel that comes before
        // Windows has begun with the request does nothing.
        let _ = std::thread::Builder::new()
            .name("security-key-cancel".into())
            .spawn(move || {
                while !done.load(Ordering::SeqCst) {
                    // SAFETY: reads one GUID, which names this request only.
                    unsafe { (webauthn.cancel)(&id) };
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
    }
}

/// Asks Windows for the signature and waits for it.
fn ask(
    webauthn: &WebAuthn,
    request: &SecurityKeyRequest,
    mut cancellation: GUID,
) -> Result<Signature, SecurityKeyFailure> {
    let failed = |what: &str| SecurityKeyFailure::Failed(what.into());
    let (application, flags, handle) =
        parts(&request.key).ok_or_else(|| failed("the key is not a security key's"))?;
    // Windows needs a window of this program to put its own over; one of
    // another program would name the wrong one.
    let window = own_window().ok_or_else(|| {
        failed("the app has no window open for Windows to show its question over")
    })?;
    let too_long = |_| failed("the request is too long");
    let wide: Vec<u16> = application.encode_utf16().chain([0]).collect();
    let mut data = request.data.clone();
    let mut handle = handle.to_vec();
    let client_data = WEBAUTHN_CLIENT_DATA {
        dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
        cbClientDataJSON: data.len().try_into().map_err(too_long)?,
        pbClientDataJSON: data.as_mut_ptr(),
        pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
    };
    let mut credential = WEBAUTHN_CREDENTIAL {
        dwVersion: WEBAUTHN_CREDENTIAL_CURRENT_VERSION,
        cbId: handle.len().try_into().map_err(too_long)?,
        pbId: handle.as_mut_ptr(),
        pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
    };
    let options = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS {
        dwVersion: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_3,
        dwTimeoutMilliseconds: u32::try_from(request.limit.as_millis()).unwrap_or(u32::MAX),
        CredentialList: WEBAUTHN_CREDENTIALS {
            cCredentials: 1,
            pCredentials: &mut credential,
        },
        dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_ANY,
        dwUserVerificationRequirement: if flags & NEEDS_VERIFICATION != 0 {
            WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED
        } else {
            WEBAUTHN_USER_VERIFICATION_REQUIREMENT_DISCOURAGED
        },
        pCancellationId: &mut cancellation,
        ..Default::default()
    };
    let mut assertion: *mut WEBAUTHN_ASSERTION = std::ptr::null_mut();
    let asked = Instant::now();
    // SAFETY: every pointer given stays valid for the call, which reads
    // them only, and writes `assertion`.
    let result = unsafe {
        (webauthn.get_assertion)(
            window,
            wide.as_ptr(),
            &client_data,
            &options,
            &mut assertion,
        )
    };
    if result < 0 {
        return Err(match failure(webauthn, result) {
            // Its own window's time ran out: some versions say cancelled.
            SecurityKeyFailure::Cancelled if asked.elapsed() >= request.limit => {
                SecurityKeyFailure::TimedOut
            }
            failure => failure,
        });
    }
    if assertion.is_null() {
        return Err(failed("Windows gave no signature"));
    }
    // SAFETY: Windows gave one assertion, whose pointers are valid for the
    // lengths beside them until it is freed, once, below.
    let signature = unsafe {
        let given = &*assertion;
        answer::signature(
            request.key.algorithm(),
            application,
            bytes(given.pbAuthenticatorData, given.cbAuthenticatorData),
            bytes(given.pbSignature, given.cbSignature),
        )
    };
    // SAFETY: as above.
    unsafe { (webauthn.free_assertion)(assertion) };
    signature.map_err(failed)
}

/// The `length` bytes at `start`, none if there are none.
///
/// # Safety
///
/// `start` is null or valid for `length` bytes for the life of the slice.
unsafe fn bytes<'a>(start: *const u8, length: u32) -> &'a [u8] {
    if start.is_null() || length == 0 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(start, length as usize) }
}

/// What Windows' failure `result` means.
fn failure(webauthn: &WebAuthn, result: HRESULT) -> SecurityKeyFailure {
    /// `HRESULT_FROM_WIN32`.
    const fn of(error: u32) -> HRESULT {
        (0x8007_0000 | error) as HRESULT
    }
    const CANCELLED: HRESULT = of(ERROR_CANCELLED);
    const TIMED_OUT: HRESULT = of(ERROR_TIMEOUT);
    match result {
        NTE_USER_CANCELLED | CANCELLED => SecurityKeyFailure::Cancelled,
        TIMED_OUT => SecurityKeyFailure::TimedOut,
        NTE_NOT_FOUND | NTE_DEVICE_NOT_FOUND => SecurityKeyFailure::NotFound,
        other => {
            // SAFETY: gives a string of its own, ending in a NUL, never
            // freed.
            let name = unsafe { text((webauthn.error_name)(other)) };
            SecurityKeyFailure::Failed(format!("Windows reported {name} (0x{other:08X})"))
        }
    }
}

/// The text at `start`, which ends in a NUL; cut to 100 characters.
///
/// # Safety
///
/// `start` is null or points to UTF-16 text ending in a NUL.
unsafe fn text(start: PCWSTR) -> String {
    if start.is_null() {
        return "an error".into();
    }
    let units: Vec<u16> = (0..100)
        .map(|at| unsafe { *start.add(at) })
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// Whether `window` is one of this process.
fn is_own(window: HWND) -> bool {
    let mut process = 0;
    // SAFETY: writes one number; any window handle will do.
    unsafe {
        GetWindowThreadProcessId(window, &mut process);
        process == GetCurrentProcessId()
    }
}

/// Whether the user can see `window` as one of a program's own: shown (or
/// minimized) and owned by no other. The window library keeps one that
/// counts as visible to Windows, but is a tool window of no size.
fn is_main(window: HWND) -> bool {
    let mut place = RECT::default();
    // SAFETY: reads what Windows knows of a window; any handle will do. It
    // writes one rectangle.
    unsafe {
        IsWindowVisible(window) != 0
            && GetWindow(window, GW_OWNER).is_null()
            && GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
            && GetWindowRect(window, &mut place) != 0
            && place.right > place.left
            && place.bottom > place.top
    }
}

/// The window of this program the user is in, else its first one in view.
fn own_window() -> Option<HWND> {
    unsafe extern "system" fn first(window: HWND, found: LPARAM) -> BOOL {
        if !is_own(window) || !is_main(window) {
            return 1;
        }
        // SAFETY: the `found` below, alive while `EnumWindows` runs.
        unsafe { *(found as *mut HWND) = window };
        0
    }
    // SAFETY: takes nothing.
    let foreground = unsafe { GetForegroundWindow() };
    if !foreground.is_null() && is_own(foreground) {
        return Some(foreground);
    }
    let mut found: *mut c_void = std::ptr::null_mut();
    // SAFETY: calls `first` before it returns, with a pointer to `found`.
    unsafe { EnumWindows(Some(first), &raw mut found as LPARAM) };
    (!found.is_null()).then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, ShowWindow, SW_SHOWNOACTIVATE, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_POPUP,
    };

    /// A window of this process, shown above the ones before it, that never
    /// takes the focus.
    struct Shown(HWND);

    impl Shown {
        fn new(style: u32, at: i32, size: i32) -> Self {
            // SAFETY: a window of a class every process has, destroyed by the
            // thread that makes it.
            let window = unsafe {
                CreateWindowExW(
                    style | WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    std::ptr::null(),
                    WS_POPUP,
                    at,
                    at,
                    size,
                    size,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            assert!(!window.is_null());
            // SAFETY: the window just made.
            unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
            Self(window)
        }
    }

    impl Drop for Shown {
        fn drop(&mut self) {
            // SAFETY: made by this thread, destroyed once.
            unsafe { DestroyWindow(self.0) };
        }
    }

    /// The window library keeps a shown window nobody sees; it comes before
    /// the app's own when that one is minimized.
    #[test]
    fn a_window_nobody_sees_is_not_the_one_to_ask_over() {
        // Where Windows puts a minimized window.
        let main = Shown::new(0, -32000, 100);
        let _tool = Shown::new(WS_EX_TOOLWINDOW | WS_EX_LAYERED, -32000, 100);
        let _empty = Shown::new(0, 0, 0);
        assert_eq!(own_window(), Some(main.0));
        drop(main);
        assert_eq!(own_window(), None);
    }

    /// The functions are there and named right; nothing is asked of a
    /// security key, and no window opens.
    #[test]
    fn the_system_library_has_every_function() {
        let Some(webauthn) = webauthn() else {
            // A server edition without it.
            return;
        };
        assert_eq!(
            failure(webauthn, NTE_USER_CANCELLED),
            SecurityKeyFailure::Cancelled
        );
        assert_eq!(
            failure(webauthn, 0x8007_05B4_u32 as HRESULT),
            SecurityKeyFailure::TimedOut
        );
        assert!(matches!(
            failure(webauthn, 0x8009_0027_u32 as HRESULT),
            SecurityKeyFailure::Failed(_)
        ));
    }
}
