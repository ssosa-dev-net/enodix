//! Named secrets: a name and a text value per workspace (credential
//! scope), for scripts and integrations. Stores keep them apart from the
//! credential profiles, so a profile and a secret can share a name.
//!
//! Listing gives names only. [`Secrets::get`] reads a value for the
//! consumers that need one (the script bridge, integrations); the
//! interface never calls it. `Debug` of a [`SecretValue`] hides it.
//!
//! A secret is sent to a proxy (a host's `proxy_login`) only once the user
//! marked it as a proxy login on this computer ([`Secrets::mark_proxy_login`],
//! #344): whoever writes the workspace must not be able to have a token
//! kept for scripts sent to a proxy of their choosing.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{CredentialStore, LoginPlaces, StoreError};
use crate::workspace::Workspace;

/// The longest secret name accepted, in characters.
pub const MAX_SECRET_NAME: usize = 100;

/// A secret's value. Its `Debug` output hides it; read it with
/// [`Self::expose`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value itself.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Overwrites the value in memory (a vault does it on drop).
    pub(crate) fn wipe(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl Drop for SecretValue {
    /// Every copy is overwritten in memory when dropped, not only let go
    /// (#355).
    fn drop(&mut self) {
        self.wipe();
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    #[error("there is no secret called {0}")]
    NotFound(String),
    #[error("a secret called {0} already exists")]
    AlreadyExists(String),
    #[error("{0}")]
    Invalid(String),
    #[error("the credential store failed: {0}")]
    Store(#[from] StoreError),
    /// The workspace's folder is not approved for the secrets stored under
    /// its identifier on this computer (#93).
    #[error(
        "this folder is not approved for the secrets stored under the workspace's identifier {0}: approve it in the app first"
    )]
    FolderNotApproved(String),
}

/// The named secrets of one workspace.
pub struct Secrets<'a> {
    store: &'a dyn CredentialStore,
    scope: String,
    /// The workspace's folder may use the secrets stored under its
    /// identifier ([`LoginPlaces::folder_access`]).
    approved: bool,
    /// Where the marks of proxy logins are kept (#344); none: no secret
    /// can be marked.
    places: Option<LoginPlaces>,
}

impl<'a> Secrets<'a> {
    pub fn new(store: &'a dyn CredentialStore, workspace: &Workspace) -> Self {
        Self {
            store,
            scope: workspace.credential_scope(),
            approved: true,
            places: None,
        }
    }

    /// These secrets, gated like the credential profiles (#93,
    /// [`super::Profiles::with_places`]): while `workspace`'s folder is not
    /// approved for its identifier, reading a value and every change are
    /// refused ([`SecretError::FolderNotApproved`]).
    pub fn with_places(mut self, places: &LoginPlaces, workspace: &Workspace) -> Self {
        self.approved = places.folder_access(workspace).approved();
        self.places = Some(places.clone());
        self
    }

    fn refuse_unapproved(&self) -> Result<(), SecretError> {
        if self.approved {
            Ok(())
        } else {
            Err(SecretError::FolderNotApproved(self.scope.clone()))
        }
    }

    /// The names of the stored secrets, by name ignoring case. Never the
    /// values.
    pub fn list(&self) -> Result<Vec<String>, SecretError> {
        let mut names = self.store.secret_names(&self.scope)?;
        names.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
        Ok(names)
    }

    /// The value of the secret called `name` (ignoring case), if there is
    /// one. For consumers that use the value; nothing shows it.
    /// Refused while the workspace's folder is not approved for them (#93).
    pub fn get(&self, name: &str) -> Result<Option<SecretValue>, SecretError> {
        self.refuse_unapproved()?;
        Ok(self.store.get_secret(&self.scope, name.trim())?)
    }

    /// Keeps a new secret; refused if one of that name (ignoring case)
    /// exists. Returns the name as stored (trimmed).
    pub fn add(&self, name: &str, value: &str) -> Result<String, SecretError> {
        self.refuse_unapproved()?;
        let name = name.trim();
        validate_name(name)?;
        validate_value(value)?;
        super::one_change(self.store, |store| {
            if store.get_secret(&self.scope, name)?.is_some() {
                return Err(SecretError::AlreadyExists(name.into()));
            }
            Ok(store.put_secret(&self.scope, name, &SecretValue::new(value))?)
        })?;
        // A mark left by a secret of that name deleted elsewhere is not
        // this one's (#344).
        self.unmark(name)?;
        Ok(name.into())
    }

    /// [`Self::add`], marked as a proxy login if `proxy_login` (#344), as
    /// one change: a mark that cannot be kept takes the new secret away
    /// again, so it is never left stored but unmarked after a save the user
    /// meant as a proxy login.
    pub fn add_as(
        &self,
        name: &str,
        value: &str,
        proxy_login: bool,
    ) -> Result<String, SecretError> {
        if proxy_login && self.places.is_none() {
            return Err(SecretError::Invalid(
                "a proxy login can only be marked in the app".into(),
            ));
        }
        let name = self.add(name, value)?;
        if proxy_login {
            if let Err(error) = self.mark_proxy_login(&name, true) {
                return match self.store.delete_secret(&self.scope, &name) {
                    Ok(_) => Err(SecretError::Invalid(format!(
                        "{name} was not saved: {error}"
                    ))),
                    Err(undo) => Err(SecretError::Invalid(format!(
                        "{name} was saved but not marked as a proxy login ({error}), and could not be taken away again ({undo}): delete it, or mark it with its Proxy box"
                    ))),
                };
            }
        }
        Ok(name)
    }

    /// Replaces the value of the secret called `name` (ignoring case),
    /// keeping its name as first written.
    pub fn replace(&self, name: &str, value: &str) -> Result<(), SecretError> {
        self.refuse_unapproved()?;
        let name = name.trim();
        validate_value(value)?;
        let stored = self
            .list()?
            .into_iter()
            .find(|stored| stored.to_lowercase() == name.to_lowercase())
            .ok_or_else(|| SecretError::NotFound(name.into()))?;
        self.store
            .put_secret(&self.scope, &stored, &SecretValue::new(value))?;
        Ok(())
    }

    /// Deletes the secret called `name` (ignoring case).
    pub fn delete(&self, name: &str) -> Result<(), SecretError> {
        self.refuse_unapproved()?;
        let name = name.trim();
        if self.store.delete_secret(&self.scope, name)? {
            // Another secret given this name later is not a proxy login
            // until marked (#344).
            self.unmark(name)
        } else {
            Err(SecretError::NotFound(name.into()))
        }
    }

    /// The stored secrets marked as proxy logins on this computer (#344),
    /// by their stored names. None without [`Self::with_places`].
    pub fn proxy_logins(&self) -> Result<Vec<String>, SecretError> {
        let Some(places) = &self.places else {
            return Ok(Vec::new());
        };
        let marked = places.proxy_logins(&self.scope);
        Ok(self
            .list()?
            .into_iter()
            .filter(|name| marked.contains(&name.to_lowercase()))
            .collect())
    }

    /// Marks the stored secret called `name` (ignoring case) as a proxy
    /// login, or (`on` false) no longer (#344). Only a marked secret is
    /// sent to the proxy a host's `proxy_login` names it for; one made for
    /// anything else (a NetBox token, a script's key) never is. Refused
    /// without [`Self::with_places`] (nowhere to keep it), and while the
    /// workspace's folder is not approved.
    pub fn mark_proxy_login(&self, name: &str, on: bool) -> Result<(), SecretError> {
        self.refuse_unapproved()?;
        let name = name.trim();
        let Some(places) = &self.places else {
            return Err(SecretError::Invalid(
                "a proxy login can only be marked in the app".into(),
            ));
        };
        if on
            && !self
                .list()?
                .iter()
                .any(|stored| stored.to_lowercase() == name.to_lowercase())
        {
            return Err(SecretError::NotFound(name.into()));
        }
        places
            .mark_proxy_login(&self.scope, name, on)
            .map_err(|error| {
                SecretError::Invalid(format!(
                    "whether {name} is a proxy login could not be kept: {error}"
                ))
            })
    }

    /// Forgets any mark of `name` as a proxy login.
    fn unmark(&self, name: &str) -> Result<(), SecretError> {
        let Some(places) = &self.places else {
            return Ok(());
        };
        if !places.is_proxy_login(&self.scope, name) {
            return Ok(());
        }
        places
            .mark_proxy_login(&self.scope, name, false)
            .map_err(|error| {
                SecretError::Invalid(format!(
                    "{name} could not be unmarked as a proxy login: {error}"
                ))
            })
    }
}

/// Names: letters, digits, `-`, `_` and `.` (ASCII), at most
/// [`MAX_SECRET_NAME`].
pub(crate) fn validate_name(name: &str) -> Result<(), SecretError> {
    if name.is_empty() {
        return Err(SecretError::Invalid("a secret needs a name".into()));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(SecretError::Invalid(
            "a secret name can only hold letters, digits, -, _ and .".into(),
        ));
    }
    if name.chars().count() > MAX_SECRET_NAME {
        return Err(SecretError::Invalid(format!(
            "a secret name can have at most {MAX_SECRET_NAME} characters"
        )));
    }
    Ok(())
}

fn validate_value(value: &str) -> Result<(), SecretError> {
    if value.is_empty() {
        return Err(SecretError::Invalid("a secret needs a value".into()));
    }
    Ok(())
}
