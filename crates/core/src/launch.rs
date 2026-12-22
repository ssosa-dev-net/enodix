//! What the app takes from its command line and environment when it starts
//! (#98).
//!
//! Anything that can set the environment of the app's process (a shortcut,
//! a wrapper script, a login script) could otherwise turn the keychain off
//! or send web links to a file. So the app honours:
//!
//! - [`DATA_DIR_VARIABLE`] always: the switch for a portable install or a
//!   separate profile, documented in the user guide;
//! - [`UPDATE_ENDPOINT_VARIABLE`] always, but only for an `https://`
//!   address or plain `http://` to this computer
//!   ([`crate::update::UpdateSource::new`]): anything else is ignored, with
//!   a warning, and the built-in release server is asked. The release key's
//!   signature check and the version check stay as they are;
//! - [`CREDENTIAL_STORE_VARIABLE`], [`WEB_LINKS_TO_VARIABLE`] and
//!   [`POLICY_FILE_VARIABLE`] (#176) only when
//!   the app is started with [`SMOKE_ARGUMENT`], the test runs' switch,
//!   which the window shows in a banner for the whole run. Without it they
//!   are ignored, with a warning.
//!
//! The same rules hold in every build, release or not: nothing here depends
//! on how the app was compiled.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use crate::policy::POLICY_FILE_VARIABLE;
use crate::update::UpdateSource;

/// The argument that marks a test run (the smoke test, the figures under
/// load): only then are [`CREDENTIAL_STORE_VARIABLE`],
/// [`WEB_LINKS_TO_VARIABLE`] and [`POLICY_FILE_VARIABLE`] honoured, and the
/// window says so.
pub const SMOKE_ARGUMENT: &str = "--smoke";

/// The data folder in place of the per-user one: a portable install, a
/// separate profile, a test's known state. Honoured always.
pub const DATA_DIR_VARIABLE: &str = "ENODIX_DATA_DIR";

/// `memory` keeps credential profiles in memory, `none` plays a system
/// without a keychain. Honoured with [`SMOKE_ARGUMENT`] only.
pub const CREDENTIAL_STORE_VARIABLE: &str = "ENODIX_CREDENTIAL_STORE";

/// A file that web links are written to, one URL per line, in place of
/// opening them in the browser. Honoured with [`SMOKE_ARGUMENT`] only.
pub const WEB_LINKS_TO_VARIABLE: &str = "ENODIX_WEB_LINKS_TO";

/// The release manifest's address in place of the built-in one: `https://`
/// or loopback only.
pub const UPDATE_ENDPOINT_VARIABLE: &str = "ENODIX_UPDATE_ENDPOINT";

/// What the app starts with, read once from its arguments and environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    /// Started with [`SMOKE_ARGUMENT`]: a test run, shown as one.
    pub smoke: bool,
    /// [`DATA_DIR_VARIABLE`].
    pub data_folder: Option<PathBuf>,
    /// [`CREDENTIAL_STORE_VARIABLE`], in a test run only.
    pub credential_store: Option<String>,
    /// [`WEB_LINKS_TO_VARIABLE`], in a test run only.
    pub web_links_to: Option<PathBuf>,
    /// [`POLICY_FILE_VARIABLE`], in a test run only: for
    /// [`crate::policy::start_test_run`].
    pub policy_file: Option<PathBuf>,
    /// [`UPDATE_ENDPOINT_VARIABLE`], when it is an address the release
    /// server may have.
    pub update_endpoint: Option<String>,
    /// One line per variable set and ignored; the shell prints them on
    /// standard error.
    pub warnings: Vec<String>,
}

impl Launch {
    /// Reads `arguments` (the program's own name left out) and the
    /// environment through `variable`.
    pub fn read<A>(arguments: A, variable: impl Fn(&str) -> Option<OsString>) -> Self
    where
        A: IntoIterator,
        A::Item: AsRef<OsStr>,
    {
        let smoke = arguments
            .into_iter()
            .any(|argument| argument.as_ref() == OsStr::new(SMOKE_ARGUMENT));
        let mut warnings = Vec::new();
        let mut test_only = |name: &str| {
            let value = variable(name)?;
            if smoke {
                Some(value)
            } else {
                warnings.push(format!(
                    "{name} is set but ignored: it is honoured only when the app is \
                     started with {SMOKE_ARGUMENT}"
                ));
                None
            }
        };
        let credential_store =
            test_only(CREDENTIAL_STORE_VARIABLE).map(|value| value.to_string_lossy().into_owned());
        let web_links_to = test_only(WEB_LINKS_TO_VARIABLE).map(PathBuf::from);
        let policy_file = test_only(POLICY_FILE_VARIABLE).map(PathBuf::from);
        let update_endpoint = variable(UPDATE_ENDPOINT_VARIABLE).and_then(|value| {
            let text = value.to_string_lossy().into_owned();
            match UpdateSource::new(&text) {
                Ok(_) => Some(text),
                Err(error) => {
                    warnings.push(format!(
                        "{UPDATE_ENDPOINT_VARIABLE} is set but ignored ({error}): it must be \
                         an https:// address or one on this computer; the built-in release \
                         server is asked"
                    ));
                    None
                }
            }
        });
        Self {
            smoke,
            data_folder: variable(DATA_DIR_VARIABLE).map(PathBuf::from),
            credential_store,
            web_links_to,
            policy_file,
            update_endpoint,
            warnings,
        }
    }

    /// What this process was started with.
    pub fn of_this_process() -> Self {
        Self::read(std::env::args_os().skip(1), |name| std::env::var_os(name))
    }
}
