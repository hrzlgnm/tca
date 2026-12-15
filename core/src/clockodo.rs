// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The Clockodo Time tracker (decisions #15, #26): connected with the login
//! email and a personal API key, which lives in the keyring and only there.
//! Every request names tca and the user in `X-Clockodo-External-Application`.

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard},
};

use keyring_core::{CredentialStore, Entry};
use reqwest::{StatusCode, blocking::Client};
use serde::Deserialize;
use url::Url;

use crate::store::{Store, StoreError, StoredTimeTracker};

/// Clockodo's API root; versions sit below it (`v2/entries`, `v4/users/me`).
pub const API_BASE: &str = "https://my.clockodo.com/api/";

/// The keyring service every tca secret is filed under.
const KEYRING_SERVICE: &str = "tca";

#[derive(Debug)]
pub enum TrackerError {
    /// No keyring (Secret Service) to keep the API key in; nothing is saved.
    NoKeyring,
    /// The login is not an email address.
    InvalidEmail,
    /// Clockodo refused the email and API key (401).
    WrongLogin,
    /// Clockodo's rate limit (429): try again later, never in a loop.
    RateLimited,
    Server(String),
    Keyring(String),
    Store(StoreError),
}

impl fmt::Display for TrackerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoKeyring => f.write_str(
                "no keyring is available to keep the API key in; start a Secret Service \
                 provider such as gnome-keyring and try again",
            ),
            Self::InvalidEmail => {
                f.write_str("enter the email address you log in to Clockodo with")
            }
            Self::WrongLogin => f.write_str("Clockodo refused this email address and API key"),
            Self::RateLimited => f.write_str("Clockodo asked tca to slow down; try again later"),
            Self::Server(what) => write!(f, "Clockodo failed: {what}"),
            Self::Keyring(what) => write!(f, "the keyring failed: {what}"),
            Self::Store(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for TrackerError {}

impl From<StoreError> for TrackerError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl From<reqwest::Error> for TrackerError {
    fn from(err: reqwest::Error) -> Self {
        Self::Server(err.without_url().to_string())
    }
}

impl From<keyring_core::Error> for TrackerError {
    fn from(err: keyring_core::Error) -> Self {
        match err {
            keyring_core::Error::NoDefaultStore | keyring_core::Error::NoStorageAccess(_) => {
                Self::NoKeyring
            }
            other => Self::Keyring(other.to_string()),
        }
    }
}

/// An email address and API key, sent with every request.
#[derive(Clone, Copy)]
pub(crate) struct Login<'a> {
    pub email: &'a str,
    pub api_key: &'a str,
}

/// Clockodo's HTTP API.
pub(crate) struct Api {
    client: Client,
    base: Url,
}

#[derive(Deserialize)]
struct MeReply {
    data: Me,
}

#[derive(Deserialize)]
struct Me {
    id: i64,
    name: String,
}

impl Api {
    fn new(base: Url) -> Self {
        Self {
            client: crate::dav::client(),
            base,
        }
    }

    /// `GET` below the API root; 401 and 429 get their own errors.
    pub(crate) fn get<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        query: &[(&str, String)],
        login: Login<'_>,
    ) -> Result<T, TrackerError> {
        let mut url = self
            .base
            .join(path)
            .map_err(|err| TrackerError::Server(err.to_string()))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let response = self
            .client
            .get(url)
            .header("Accept", "application/json")
            .header("X-ClockodoApiUser", login.email)
            .header("X-ClockodoApiKey", login.api_key)
            .header(
                "X-Clockodo-External-Application",
                format!("tca;{}", login.email),
            )
            .send()?;
        match response.status() {
            status if status.is_success() => serde_json::from_str(&response.text()?)
                .map_err(|err| TrackerError::Server(format!("{path} sent {err}"))),
            StatusCode::UNAUTHORIZED => Err(TrackerError::WrongLogin),
            StatusCode::TOO_MANY_REQUESTS => Err(TrackerError::RateLimited),
            status => Err(TrackerError::Server(format!("{path} answered {status}"))),
        }
    }

    fn me(&self, login: Login<'_>) -> Result<Me, TrackerError> {
        Ok(self.get::<MeReply>("v4/users/me", &[], login)?.data)
    }
}

/// Connects, lists and disconnects the one Time tracker, keeping its API
/// key in the keyring and only there.
pub struct TimeTracker {
    keyring: Option<Arc<CredentialStore>>,
    pub(crate) api: Api,
}

impl TimeTracker {
    /// `keyring` is `None` when the platform has no credential store;
    /// connecting then stops with [`TrackerError::NoKeyring`].
    pub fn new(keyring: Option<Arc<CredentialStore>>, base: Url) -> Self {
        Self {
            keyring,
            api: Api::new(base),
        }
    }

    /// Clockodo itself, with the platform keyring `keyring` installed as
    /// the default store, if it could.
    pub fn with_default_keyring() -> Self {
        Self::new(
            keyring_core::get_default_store(),
            Url::parse(API_BASE).expect("a valid URL"),
        )
    }

    /// Checks the email and API key with Clockodo, then stores them; it
    /// also logs a tracker that needs login in again. A different login
    /// replaces the connected one, key and all.
    pub fn connect(
        &self,
        store: &Mutex<Store>,
        email: &str,
        api_key: &str,
    ) -> Result<StoredTimeTracker, TrackerError> {
        let keyring = self.keyring()?;
        let email = email.trim();
        if !email.contains('@') || email.contains(char::is_whitespace) {
            return Err(TrackerError::InvalidEmail);
        }
        let me = self.api.me(Login { email, api_key })?;
        let connected = StoredTimeTracker {
            email: email.to_owned(),
            user_id: me.id,
            user_name: me.name,
            needs_login: false,
        };
        // Built before anything is stored, so its failure changes nothing.
        let key_entry = entry(keyring, email)?;
        let store = lock(store);
        let before = store.time_tracker()?;
        // The row first, then the key: undoing a row is reliable, undoing a
        // keyring write is not.
        store.set_time_tracker(&connected)?;
        if let Err(err) = key_entry.set_password(api_key) {
            match &before {
                Some(before) => store.set_time_tracker(before)?,
                None => store.remove_time_tracker()?,
            }
            return Err(err.into());
        }
        if let Some(before) = before.filter(|before| before.email != email) {
            // Best effort: the old key is unreachable from tca either way,
            // and the connection has already succeeded.
            if let Ok(old) = entry(keyring, &before.email) {
                let _ = old.delete_credential();
            }
        }
        Ok(connected)
    }

    /// The connected Time tracker, if any. One whose key the keyring can't
    /// give (missing, locked, or no keyring at all) needs login.
    pub fn status(&self, store: &Mutex<Store>) -> Result<Option<StoredTimeTracker>, TrackerError> {
        let Some(mut tracker) = lock(store).time_tracker()? else {
            return Ok(None);
        };
        if !tracker.needs_login && !matches!(self.api_key(&tracker.email), Ok(Some(_))) {
            tracker.needs_login = true;
        }
        Ok(Some(tracker))
    }

    /// The API key for `email`, if the keyring still has it.
    pub fn api_key(&self, email: &str) -> Result<Option<String>, TrackerError> {
        match entry(self.keyring()?, email)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Forgets the Time tracker and its API key. The key goes first, so a
    /// keyring failure leaves the tracker whole to retry.
    pub fn disconnect(&self, store: &Mutex<Store>) -> Result<(), TrackerError> {
        let store = lock(store);
        let Some(tracker) = store.time_tracker()? else {
            return Ok(());
        };
        match entry(self.keyring()?, &tracker.email)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => {}
            Err(err) => return Err(err.into()),
        }
        store.remove_time_tracker()?;
        Ok(())
    }

    fn keyring(&self) -> Result<&Arc<CredentialStore>, TrackerError> {
        self.keyring.as_ref().ok_or(TrackerError::NoKeyring)
    }
}

fn lock(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The API key's keyring entry; `clockodo:` keeps it apart from Accounts.
fn entry(keyring: &Arc<CredentialStore>, email: &str) -> Result<Entry, TrackerError> {
    Ok(keyring.build(KEYRING_SERVICE, &format!("clockodo:{email}"), None)?)
}
