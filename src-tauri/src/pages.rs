//! What every window of the app is built with, and where its page may go
//! (#493).
//!
//! Which commands a page may call is in `permissions/`, one list per kind of
//! window, and `capabilities/` says which windows get which list.

use tauri::webview::NewWindowResponse;
use tauri::{Manager, Url, WebviewUrl, WebviewWindowBuilder};

use crate::{AppHandle, Runtime, TestRun, HTTPS_SCHEME};

/// WebKitGTK's page about its own graphics, which the Linux desktop check
/// (`scripts/linux-desktop-check.mjs`) reads in a run started with `--smoke`.
const GRAPHICS_PAGE: &str = "webkit://gpu";

/// A window of the app showing its page, still without its title, size and
/// place. Every window is built from this one.
///
/// Its page stays the app's own: it goes to no other address, and opens no
/// window. The app's own windows are opened by its commands.
pub(crate) fn window(
    app: &AppHandle,
    label: impl Into<String>,
) -> WebviewWindowBuilder<'_, Runtime, AppHandle> {
    let own = own_address(app);
    let smoke = app.state::<TestRun>().smoke;
    let window = WebviewWindowBuilder::new(app, label, WebviewUrl::default())
        .use_https_scheme(HTTPS_SCHEME)
        .general_autofill_enabled(false)
        .on_navigation(move |to| may_go(&own, to, smoke))
        .on_new_window(|_, _| NewWindowResponse::Deny);
    // What the engine is started with (#447). A window without it would be
    // started otherwise than the others, which the engine refuses.
    #[cfg(all(windows, not(test)))]
    if let Some(environment) = crate::engine::environment(app) {
        return window.with_environment(environment);
    }
    window
}

/// What each window gets as soon as its webview is there, whoever builds it:
/// on Windows, the browser's own keys off, F5 and Ctrl+R above all (#543).
/// They stay under `tauri dev`, to load a changed page anew.
pub(crate) fn as_opened() -> tauri::plugin::TauriPlugin<Runtime> {
    tauri::plugin::Builder::new("pages")
        .on_webview_ready(|webview| {
            #[cfg(all(windows, not(test)))]
            if !tauri::is_dev() {
                let _ = webview.with_webview(|platform| {
                    if let Err(error) = crate::engine::keys_to_the_page(&platform) {
                        eprintln!("the web engine keeps its own keys: {error}");
                    }
                });
            }
            #[cfg(not(all(windows, not(test))))]
            let _ = webview;
        })
        .build()
}

/// Where the app's pages are: the address Tauri gives them, or the
/// development server's under `tauri dev`.
fn own_address(app: &AppHandle) -> Url {
    let served = app.config().build.dev_url.clone();
    served.filter(|_| tauri::is_dev()).unwrap_or_else(|| {
        let address = match (cfg!(windows), HTTPS_SCHEME) {
            (true, true) => "https://tauri.localhost",
            (true, false) => "http://tauri.localhost",
            (false, _) => "tauri://localhost",
        };
        address.parse().expect("the app's address is one")
    })
}

/// Whether a page at `own` may go to the address `to`.
fn may_go(own: &Url, to: &Url, smoke: bool) -> bool {
    // Compared in parts: an address of another scheme than the web's
    // (`tauri:`) has no origin that equals another.
    let ours = to.scheme() == own.scheme()
        && to.host() == own.host()
        && to.port_or_known_default() == own.port_or_known_default();
    ours || (smoke && to.as_str() == GRAPHICS_PAGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goes(own: &str, to: &str, smoke: bool) -> bool {
        may_go(&own.parse().unwrap(), &to.parse().unwrap(), smoke)
    }

    #[test]
    fn a_page_goes_to_the_apps_own_address_only() {
        for own in [
            "https://tauri.localhost",
            "tauri://localhost",
            "http://localhost:1420",
        ] {
            assert!(goes(own, own, false), "{own}");
            assert!(goes(own, &format!("{own}/index.html?a#b"), false), "{own}");
            for elsewhere in [
                "https://example.com/",
                "https://tauri.localhost.example.com/",
                "https://tauri.localhost:8443/",
                "http://tauri.localhost/",
                "http://localhost/",
                "http://localhost:1421/",
                "tauri://example.com/",
                "file:///etc/passwd",
                "data:text/html,hello",
                "about:blank",
                GRAPHICS_PAGE,
            ] {
                assert!(!goes(own, elsewhere, false), "{own} to {elsewhere}");
            }
        }
    }

    #[test]
    fn a_test_run_may_also_read_the_engines_graphics_page() {
        assert!(goes("tauri://localhost", GRAPHICS_PAGE, true));
        assert!(!goes("tauri://localhost", "webkit://memory", true));
        assert!(!goes("tauri://localhost", "https://example.com/", true));
    }
}
