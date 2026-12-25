//! The WebView2 environment every window of the app shares on Windows
//! (#447): what the engine is started with.
//!
//! wry makes one itself when it is given none, but has no way to say that
//! the engine must keep its crash reports: by default a crashed process of
//! WebView2 has its memory dump sent to Microsoft, and the page's holds what
//! its terminals showed. The rest is as wry makes it (`create_environment`
//! in its `webview2/mod.rs`): a change of wry's version means a look there.
//!
//! WebView2's objects belong to the app's own thread, where its messages are
//! handled, and are used only there.
//!
//! Also here: the browser's own keys, which every window has off (#543).

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{mpsc, OnceLock};

use tauri::webview::PlatformWebview;
use tauri::Manager;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2AcceleratorKeyPressedEventArgs2,
    ICoreWebView2Environment, ICoreWebView2EnvironmentOptions, ICoreWebView2Settings3,
};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2EnvironmentCompletedHandler,
};
use windows_core::{Interface, PCWSTR};
use windows_sys::Win32::Globalization::{
    GetUserDefaultUILanguage, LCIDToLocaleName, LOCALE_ALLOW_NEUTRAL_NAMES, MAX_LOCALE_NAME,
};
use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
};

use crate::AppHandle;

/// What every window's WebView2 is started with (#115). wry's own defaults
/// (no mini menu, no PDF menu, no SmartScreen, sound without a click),
/// which giving any arguments replaces, and three more: left to itself
/// WebView2 fetches Edge's configuration from `config.edge.skype.com` (with
/// a client id, the OS version and the install date), looks the name
/// `wpad` up for a proxy script and, a minute in, asks
/// `edge.microsoft.com` for component updates and downloads them. The page
/// is the app's own and never leaves the computer, so it needs no
/// background networking, no proxy and no components. The nine features
/// after wry's three are Edge's sign-in with the Windows account (#135):
/// on a computer signed in to a Microsoft account the engine's sign-in
/// library (OneAuth) otherwise fetches that account's profile from
/// Microsoft's Office servers a few seconds after a start; see
/// docs/trust.md. Every window must use the same arguments: WebView2
/// refuses another set for the same data folder.
const WEBVIEW_ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,msOneAuthWAM,msForceOneAuthWAM,msOneAuthIDHRD,msLoadOneAuthInBackground,msImplicitSignin,msImplicitSignInNetworkRetry,msM365LinksImplicitSignin,msSeamlessWebToBrowserSignIn,msEnableWebToBrowserSignIn --autoplay-policy=no-user-gesture-required --disable-background-networking --no-proxy-server --disable-component-update";

/// The environment, on its way between threads. Never used on another than
/// the app's own.
struct Carried(ICoreWebView2Environment);

// SAFETY: only the pointer moves. `start` makes it and `environment` copies
// it on the app's thread, and wry, which gets the copy, uses it there.
unsafe impl Send for Carried {}
// SAFETY: as above: `environment` reads it on the app's thread only.
unsafe impl Sync for Carried {}

/// Kept until the process ends, never released: the engine's library may be
/// unloaded by then.
static ENVIRONMENT: OnceLock<Carried> = OnceLock::new();

/// Makes the environment, before the first window, or says why it cannot be
/// made. On the app's own thread.
pub(crate) fn start(app: &AppHandle) -> Result<(), String> {
    // Where Tauri has a window's data without being told.
    let folder = app
        .path()
        .app_local_data_dir()
        .map_err(|error| format!("Its data folder cannot be found: {error}"))?;
    std::fs::create_dir_all(&folder).map_err(|error| {
        format!(
            "Its data folder {} cannot be made: {error}",
            folder.display()
        )
    })?;
    let made = create(None, &folder).map_err(|error| broken(&error))?;
    let _ = ENVIRONMENT.set(Carried(made));
    Ok(())
}

/// Says in a window of Windows' own why the app `name` ends: without the
/// engine it has none to say it in, and a release build has no console. Left
/// to Tauri, the failure would end the app with nothing shown. Returns once
/// the user closed it.
pub(crate) fn tell_it_cannot_start(name: &str, why: &str) {
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (text, title) = (wide(&format!("{name} cannot start.\n\n{why}")), wide(name));
    // SAFETY: both texts end in a zero and outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// What to say when WebView2 fails with `error`.
fn broken(error: &webview2_com::Error) -> String {
    // Its own text for the others is for a developer.
    let error = match error {
        webview2_com::Error::WindowsError(error) => error.to_string(),
        other => other.to_string(),
    };
    format!(
        "Microsoft Edge WebView2, which draws its window, did not start.\n\n\
         Windows says: {error}\n\n\
         Repair Microsoft Edge WebView2 Runtime under Windows' installed apps, or install it from {DOWNLOAD}"
    )
}

/// Microsoft's page for the engine.
const DOWNLOAD: &str = "https://developer.microsoft.com/microsoft-edge/webview2";

/// The environment for a window about to be built, on any thread. None when
/// the app is ending, and no window can be built either.
pub(crate) fn environment(app: &AppHandle) -> Option<ICoreWebView2Environment> {
    let (tx, rx) = mpsc::channel();
    // At once when this is the app's thread.
    app.run_on_main_thread(move || {
        let _ = tx.send(ENVIRONMENT.get().map(|kept| Carried(kept.0.clone())));
    })
    .ok()?;
    rx.recv().ok()?.map(|carried| carried.0)
}

/// The environment for the data `folder`, with the installed engine, or the
/// one in the folder `engine`.
fn create(engine: Option<&Path>, folder: &Path) -> webview2_com::Result<ICoreWebView2Environment> {
    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
    let (engine, folder) = (engine.map(wide), wide(folder));
    let options = ICoreWebView2EnvironmentOptions::from(options());
    let (tx, rx) = mpsc::channel();
    let made = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |result, environment| {
            let _ = tx.send(result.and_then(|()| {
                environment
                    .ok_or_else(|| windows_core::Error::from(windows_core::HRESULT(E_POINTER)))
            }));
            Ok(())
        },
    ));
    // SAFETY: the paths end in a zero and outlive the call; the objects are
    // used on this thread, whose messages `wait_with_pump` handles.
    unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        CreateCoreWebView2EnvironmentWithOptions(
            engine
                .as_ref()
                .map_or(PCWSTR::null(), |engine| PCWSTR(engine.as_ptr())),
            PCWSTR(folder.as_ptr()),
            &options,
            &made,
        )?;
    }
    Ok(webview2_com::wait_with_pump(rx)??)
}

/// COM's "invalid pointer": the engine said yes and gave nothing.
const E_POINTER: i32 = 0x8000_4003_u32 as i32;

fn options() -> CoreWebView2EnvironmentOptions {
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: the options are this function's own: nothing else reads them.
    unsafe {
        options.set_additional_browser_arguments(WEBVIEW_ARGUMENTS.into());
        options.set_language(language());
        // "Windows won't send crash data to Microsoft endpoint": the dumps
        // stay in the engine's folder (docs/trust.md).
        options.set_is_custom_crash_reporting_enabled(true);
    }
    options
}

/// The language Windows shows itself in, such as `en-US`: the engine's own
/// texts, such as a field's menu, are in it.
fn language() -> String {
    let mut name = [0_u16; MAX_LOCALE_NAME as usize];
    // SAFETY: the length given is the buffer's.
    let length = unsafe {
        LCIDToLocaleName(
            u32::from(GetUserDefaultUILanguage()),
            name.as_mut_ptr(),
            name.len() as i32,
            LOCALE_ALLOW_NEUTRAL_NAMES,
        )
    };
    // The length counts the zero at the end; 0 is a failure.
    let length = usize::try_from(length).unwrap_or(0).saturating_sub(1);
    String::from_utf16_lossy(&name[..length])
}

/// Turns the browser's own keys off in a window (#543): F5 and Ctrl+R load
/// its page anew, which ends the sessions of the main window. Every key
/// still reaches the page, and so the terminal in it.
///
/// The setting for all of them holds from the page's next load, which a
/// window of the app may never see, so each key is told as it is pressed
/// too. An engine too old for the second has the first.
pub(crate) fn keys_to_the_page(platform: &PlatformWebview) -> windows_core::Result<()> {
    let handler = AcceleratorKeyPressedEventHandler::create(Box::new(|_, args| {
        if let Some(args) = args {
            let args = args.cast::<ICoreWebView2AcceleratorKeyPressedEventArgs2>()?;
            // SAFETY: the engine's own event, on its thread.
            unsafe { args.SetIsBrowserAcceleratorKeyEnabled(false)? };
        }
        Ok(())
    }));
    let controller = platform.controller();
    let mut token = 0;
    // SAFETY: COM calls on the webview's own thread, where `with_webview`
    // runs this.
    unsafe {
        controller.add_AcceleratorKeyPressed(&handler, &mut token)?;
        let settings = controller.CoreWebView2()?.Settings()?;
        settings
            .cast::<ICoreWebView2Settings3>()?
            .SetAreBrowserAcceleratorKeysEnabled(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use webview2_com::take_pwstr;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2EnvironmentOptions3;
    use windows_core::{BOOL, PWSTR};

    /// As with a broken WebView2: the folder that should hold it is empty.
    #[test]
    fn an_engine_that_cannot_start_is_told_with_the_reason() {
        let (engine, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let error = create(Some(engine.path()), data.path()).err().unwrap();
        let told = broken(&error);
        assert!(told.contains("Windows says: "), "{told}");
        assert!(told.contains("(0x8"), "no code: {told}");
        assert!(!told.contains("HRESULT("), "{told}");
        assert!(told.contains(DOWNLOAD), "{told}");
    }

    /// Asked as the engine asks them.
    #[test]
    fn the_engine_is_told_to_keep_its_crash_reports() {
        let options = ICoreWebView2EnvironmentOptions::from(options());
        let mut kept = BOOL(0);
        let mut arguments = PWSTR::null();
        let mut language = PWSTR::null();
        // SAFETY: the pointers are to this test's own variables, and
        // `take_pwstr` frees each text once.
        let (arguments, language) = unsafe {
            options
                .cast::<ICoreWebView2EnvironmentOptions3>()
                .unwrap()
                .IsCustomCrashReportingEnabled(&mut kept)
                .unwrap();
            options.AdditionalBrowserArguments(&mut arguments).unwrap();
            options.Language(&mut language).unwrap();
            (take_pwstr(arguments), take_pwstr(language))
        };
        assert!(kept.as_bool());
        assert_eq!(arguments, WEBVIEW_ARGUMENTS);
        assert!(language.len() >= 2, "{language:?}");
    }
}
