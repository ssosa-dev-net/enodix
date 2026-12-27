//! What every window of the app is built with, and where its page may go
//! (#493).
//!
//! Which commands a page may call is in `permissions/`, one list per kind of
//! window, and `capabilities/` says which windows get which list.

use enodix_core::layout::SESSION_WINDOW_MIN_SIZE;
use enodix_core::preferences::{DarkTheme, LightTheme, Preferences, Theme};
use tauri::webview::NewWindowResponse;
use tauri::window::Color;
use tauri::{Manager, Url, WebviewUrl, WebviewWindowBuilder};

use crate::preferences::UserPreferences;
use crate::{AppHandle, Runtime, TestRun, HTTPS_SCHEME};

/// The smallest inner size of the main window, in logical pixels.
pub(crate) const MAIN_WINDOW_MIN_SIZE: (f64, f64) = (480.0, 320.0);

/// The ground of the theme chosen, which a window has where its page is not
/// drawn (yet); `system` says which theme the system's own choice is.
/// These are the `--bg` of `src/themes.css`.
fn ground(chosen: &Preferences, system: tauri::Theme) -> Color {
    let theme = match (chosen.theme, system) {
        (Theme::System, tauri::Theme::Dark) => Theme::Dark,
        (theme, _) => theme,
    };
    let (red, green, blue) = match (theme, chosen.dark_theme, chosen.light_theme) {
        (Theme::Dark, DarkTheme::Graphite, _) => (0x1a, 0x1c, 0x1c),
        (Theme::Dark, DarkTheme::Dusk, _) => (0x2a, 0x2e, 0x33),
        (Theme::Dark, DarkTheme::Ember, _) => (0x1d, 0x19, 0x16),
        (Theme::Dark, DarkTheme::HighContrast, _) => (0x00, 0x00, 0x00),
        (Theme::Dark, DarkTheme::Nord, _) => (0x2e, 0x34, 0x40),
        (Theme::Dark, DarkTheme::GruvboxDark, _) => (0x28, 0x28, 0x28),
        (Theme::Dark, DarkTheme::Dracula, _) => (0x28, 0x2a, 0x36),
        (Theme::Dark, DarkTheme::SolarizedDark, _) => (0x00, 0x2b, 0x36),
        (Theme::Light | Theme::System, _, LightTheme::Daylight) => (0xec, 0xee, 0xee),
        (Theme::Light | Theme::System, _, LightTheme::Fog) => (0xc9, 0xcd, 0xce),
        (Theme::Light | Theme::System, _, LightTheme::SolarizedLight) => (0xee, 0xe8, 0xd5),
    };
    Color(red, green, blue, 255)
}

/// The ground a window is built with, if it is known by then: a theme that
/// is chosen is, the system's own only where `system` says it. Otherwise the
/// window is asked once there is one (`as_opened`).
fn first_ground(chosen: &Preferences, system: Option<tauri::Theme>) -> Option<Color> {
    let known = system.or((chosen.theme != Theme::System).then_some(tauri::Theme::Light))?;
    Some(ground(chosen, known))
}

/// Whether Windows shows its apps dark, asked before there is a window: the
/// engine takes over half a second to show the first page, and a window that
/// only then gets its ground is white until then (#705).
#[cfg(windows)]
fn system_theme() -> Option<tauri::Theme> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = wide("AppsUseLightTheme");
    let mut light = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: both names end with a nul, and `light` has the `size` given.
    let error = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut light).cast(),
            &mut size,
        )
    };
    // Not there: light, as Windows itself takes it.
    Some(if error == 0 && light == 0 {
        tauri::Theme::Dark
    } else {
        tauri::Theme::Light
    })
}

/// Elsewhere only a window can be asked.
#[cfg(not(windows))]
fn system_theme() -> Option<tauri::Theme> {
    None
}

/// Gives `webview` and its window the ground of the theme chosen, so that a
/// new window does not flash white, nor an old one its former theme.
pub(crate) fn show_ground(webview: &tauri::Webview<Runtime>, chosen: &Preferences) {
    let window = webview.window();
    let ground = ground(chosen, window.theme().unwrap_or(tauri::Theme::Light));
    let _ = window.set_background_color(Some(ground));
    let _ = webview.set_background_color(Some(ground));
}

/// Gives `webview` the interface size chosen (#705): the engine's own zoom,
/// so that everything keeps its proportions. The smallest size of its window
/// grows with it, or the window's buttons would no longer fit.
pub(crate) fn show_size(webview: &tauri::Webview<Runtime>, chosen: &Preferences) {
    let zoom = f64::from(chosen.interface_size) / 100.0;
    if let Err(error) = webview.set_zoom(zoom) {
        eprintln!("the interface size could not be set: {error}");
    }
    let window = webview.window();
    let (width, height) = if window.label() == crate::MAIN_WINDOW {
        MAIN_WINDOW_MIN_SIZE
    } else {
        SESSION_WINDOW_MIN_SIZE
    };
    let least = tauri::LogicalSize::new(width * zoom.max(1.0), height * zoom.max(1.0));
    let _ = window.set_min_size(Some(least));
}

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
    let chosen = app
        .try_state::<UserPreferences>()
        .map(|preferred| preferred.lock().clone());
    let window = match chosen.and_then(|chosen| first_ground(&chosen, system_theme())) {
        Some(ground) => window.background_color(ground),
        None => window,
    };
    // What the engine is started with (#447). A window without it would be
    // started otherwise than the others, which the engine refuses.
    #[cfg(all(windows, not(test)))]
    if let Some(environment) = crate::engine::environment(app) {
        return window.with_environment(environment);
    }
    window
}

/// What each window gets as soon as its webview is there, whoever builds it:
/// its theme's ground, its interface size, and on Windows the browser's own keys off, F5 and Ctrl+R above all (#543).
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
            // Read first: the window is asked for its theme without the lock.
            let chosen = webview
                .app_handle()
                .try_state::<UserPreferences>()
                .map(|preferred| preferred.lock().clone());
            if let Some(chosen) = chosen {
                show_ground(&webview, &chosen);
                show_size(&webview, &chosen);
            }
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
    fn a_window_is_built_with_the_ground_it_is_known_to_get() {
        use tauri::Theme::{Dark, Light};
        let with = |theme| Preferences {
            theme,
            ..Preferences::default()
        };
        let system = with(Theme::System);
        assert_eq!(first_ground(&system, None), None);
        for theme in [Dark, Light] {
            assert_eq!(
                first_ground(&system, Some(theme)),
                Some(ground(&system, theme))
            );
        }
        assert_ne!(ground(&system, Dark), ground(&system, Light));
        // A theme that is chosen counts, whatever the system's is.
        for (chosen, other) in [(Theme::Dark, Light), (Theme::Light, Dark)] {
            let chosen = with(chosen);
            assert_eq!(first_ground(&chosen, None), Some(ground(&chosen, other)));
            assert_eq!(
                first_ground(&chosen, Some(other)),
                Some(ground(&chosen, other))
            );
        }
    }

    #[test]
    fn a_test_run_may_also_read_the_engines_graphics_page() {
        assert!(goes("tauri://localhost", GRAPHICS_PAGE, true));
        assert!(!goes("tauri://localhost", "webkit://memory", true));
        assert!(!goes("tauri://localhost", "https://example.com/", true));
    }
}
