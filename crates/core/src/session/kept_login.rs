//! The login the user typed for a tab that connects by itself (Port
//! forwards, #126; Files, #453), kept here so that connecting again need
//! not ask for it, and so that the page never holds it. One rule for both
//! tabs, a terminal's reconnect by hand
//! ([`Reconnection::work_out_confirmed`]): it goes to another address only
//! once the user says yes. It is let go once a device may have refused it,
//! when the vault locks and when the tab's connection is closed.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::connection::FileConnection;
use super::origin::{HostOrigin, HostSession, ReconnectRefused, Reconnection};
use crate::credentials::{AddressChange, Profiles};
use crate::workspace::HostMove;

/// How a connection with a login the user typed was asked for, the login
/// included (wiped when dropped); nothing with a stored profile, or once
/// the login was let go. A clone is the same login: letting go of one lets
/// go of all.
#[derive(Clone, Default)]
pub(crate) struct KeptLogin(Arc<Mutex<Option<HostOrigin>>>);

impl KeptLogin {
    /// Keeps `origin` if its login was typed.
    pub(crate) fn of(origin: HostOrigin) -> Self {
        Self(Arc::new(Mutex::new(origin.is_typed().then_some(origin))))
    }

    fn origin(&self) -> MutexGuard<'_, Option<HostOrigin>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_kept(&self) -> bool {
        self.origin().is_some()
    }

    /// Wipes it.
    pub(crate) fn let_go(&self) {
        self.origin().take();
    }

    /// The session that connects again with it: refused with
    /// [`ReconnectRefused::AddressToConfirm`] while the host is at another
    /// address than it was typed for and that is not among `confirmed`.
    /// `None`: nothing is kept.
    pub(crate) fn again(
        &self,
        profiles: &Profiles<'_>,
        confirmed: &[AddressChange],
    ) -> Option<Result<HostSession, ReconnectRefused>> {
        let origin = self.origin().clone()?;
        let worked_out = Reconnection::work_out_confirmed(&origin, Some(profiles), confirmed);
        Some(worked_out.and_then(|reconnection| match reconnection {
            Reconnection::Again(session) => Ok(session),
            // Of a workspace no longer open, whose tabs are closed.
            Reconnection::AsMade { .. } => Err(ReconnectRefused::Gone {
                name: origin.name().to_owned(),
            }),
        }))
    }

    /// The hosts of `moves` in the workspace at `root` have new ids: it is
    /// for the new ones, as a session's is
    /// ([`super::SessionManager::move_hosts`]).
    pub(crate) fn follow(&self, root: &Path, moves: &[HostMove]) {
        if let Some(origin) = self.origin().as_mut() {
            origin.follow(root, moves);
        }
    }

    /// The login failed: unless nothing of it was sent (`unsent`), it is
    /// let go, as another try could lock the account. Whether it is kept.
    pub(crate) fn after_failure(&self, unsent: bool) -> bool {
        if !unsent {
            self.let_go();
        }
        self.is_kept()
    }

    /// The login made `connection`: let go if the device refused the typed
    /// password and took another answer, or had a new one set. Whether it
    /// is kept.
    pub(crate) fn after_login(&self, connection: &FileConnection) -> bool {
        self.after_failure(connection.password_stands())
    }
}
