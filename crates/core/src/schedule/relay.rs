//! The app program's relay mode (#329, Windows): a scheduled task starts
//! the app's program with [`RELAY_ARGUMENT`] and a [`relay_token`]; the
//! program opens no window and no web view, starts the headless binary
//! beside itself with the arguments the token packs (with no console
//! window, so nothing flashes on screen) and ends with its exit status.
//!
//! What it cannot be made to do: start any program but the headless
//! binary beside it (the path is never an argument), start the binary for
//! anything but a scheduled `run` or `backup` with a digest
//! ([`read_relay_token`]), or open anything on screen. It runs as whoever
//! starts it, so it gives nobody a right they do not have: anything that
//! can start it could start the headless binary itself.
//!
//! [`relay_token`]: super::relay_token

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};

use super::task::{read_relay_token, RelayRefused, RELAY_ARGUMENT};
use crate::launch::DATA_DIR_VARIABLE;

/// The exit status when the relay refuses what it was given, or the
/// headless binary cannot be started (the binary's own "refused").
const REFUSED: i32 = 1;
/// The exit status when the arguments are not the relay's two.
const USAGE: i32 = 2;

/// Runs the relay when `arguments` (the program's own, the program first)
/// ask for it: the exit status to end with. `None` when they do not
/// (the app starts as usual).
pub fn relay(arguments: impl IntoIterator<Item = OsString>) -> Option<i32> {
    let mut arguments = arguments.into_iter().skip(1);
    if arguments.next()? != RELAY_ARGUMENT {
        return None;
    }
    let token = arguments.next();
    if arguments.next().is_some() {
        return Some(refused(&RelayRefused::Arguments, USAGE));
    }
    let Some(token) = token.as_ref().and_then(|token| token.to_str()) else {
        return Some(refused(&RelayRefused::Arguments, USAGE));
    };
    let run = match read_relay_token(token) {
        Ok(run) => run,
        Err(error) => return Some(refused(&error, REFUSED)),
    };
    let Some(cli) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(Path::parent)
        .map(|folder| folder.join(format!("enodix-cli{}", std::env::consts::EXE_SUFFIX)))
        .filter(|cli| cli.is_file())
    else {
        eprintln!("the headless binary is not beside the app");
        return Some(REFUSED);
    };
    let mut command = Command::new(&cli);
    command
        .args(&run.arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match &run.data_folder {
        Some(folder) => command.env(DATA_DIR_VARIABLE, folder),
        None => command.env_remove(DATA_DIR_VARIABLE),
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(crate::process::NO_WINDOW);
    }
    Some(match command.status() {
        Ok(status) => status.code().unwrap_or(REFUSED),
        Err(error) => {
            eprintln!("could not start {}: {error}", cli.display());
            REFUSED
        }
    })
}

fn refused(error: &RelayRefused, status: i32) -> i32 {
    eprintln!("{error}");
    status
}
