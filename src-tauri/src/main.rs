// No console window next to the app in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Started by a scheduled task as the relay of a scheduled run (#329):
    // the headless binary beside it runs, with no window and no web view.
    if let Some(status) = enodix_core::schedule::relay(std::env::args_os()) {
        std::process::exit(status);
    }
    enodix_app::run()
}
