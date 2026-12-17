// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The Clockodo Time tracker (decisions #15, #26): connected with the login
//! email and a personal API key, which lives in the keyring and only there.
//! Every request names the application and the user in
//! `X-Clockodo-External-Application`: tca's configured identifier, then the
//! login email (#130).
//!
//! A deliberate deviation: Clockodo documents this header as
//! `<project>;<project contact email>`. tca follows only the `<name>;<email>`
//! shape; its email half is the login email of the user who connected, not
//! a project contact address. Don't "correct" it to one.

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard},
};

use jiff::{SignedDuration, Timestamp};
use keyring_core::{CredentialStore, Entry};
use reqwest::{
    StatusCode,
    blocking::{Client, RequestBuilder},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use url::Url;

use crate::store::{
    Store, StoreError, StoredTimeCustomerColor, StoredTimeEntry, StoredTimeTracker,
};

/// Clockodo's API root; versions sit below it (`v2/entries`, `v4/users/me`).
pub const API_BASE: &str = "https://my.clockodo.com/api/";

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
    /// No Time tracker, or one whose key is refused or gone.
    NeedsLogin,
    /// Clockodo refused the request (400, 403, 409) and said why;
    /// nothing changed.
    Refused(String),
    /// Clockodo has no such resource (404): kept distinct from a
    /// refusal, because only a 404 proves a deleted entry is gone.
    NotFound(String),
    /// The entry changed after tca loaded it. The cache is reconciled
    /// when the same Time tracker is still connected, and no PUT is sent.
    Stale(String),
    /// The request never got an answer (connect failure, timeout, a body
    /// cut short): Clockodo may or may not have acted on it.
    Unreachable(String),
    /// A booking tca could not confirm either way: the POST got no answer,
    /// and neither did the check for its entry.
    Uncertain(String),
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
            Self::NeedsLogin => f.write_str("connect Clockodo again in Settings"),
            Self::Refused(message) | Self::NotFound(message) | Self::Stale(message) => {
                f.write_str(message)
            }
            Self::Unreachable(what) => write!(f, "could not reach Clockodo: {what}"),
            Self::Uncertain(what) => write!(
                f,
                "Clockodo did not answer ({what}), so tca can't tell whether it booked the \
                 entry; check the Time-entry lane before booking again"
            ),
            Self::Server(what) => write!(f, "Clockodo failed: {what}"),
            Self::Keyring(what) => write!(f, "the keyring failed: {what}"),
            Self::Store(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for TrackerError {}

/// Clockodo's refusal message for a non-success body, or a generic one.
fn refusal_message(body: &str, status: reqwest::StatusCode) -> String {
    serde_json::from_str::<ErrorReply>(body)
        .ok()
        .and_then(|reply| reply.error.message)
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| format!("Clockodo refused it ({status})"))
}

impl From<StoreError> for TrackerError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl From<reqwest::Error> for TrackerError {
    fn from(err: reqwest::Error) -> Self {
        Self::Unreachable(err.without_url().to_string())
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
    /// The application's identifier, which names it to Clockodo.
    app_id: String,
}

#[derive(Deserialize)]
struct MeReply {
    data: Me,
}

#[derive(Deserialize)]
struct Me {
    id: i64,
    name: String,
    /// Fixed edit lock (`YYYY-MM-DD`): entries starting before it are
    /// locked. Absent when the API version in use omits it.
    #[serde(default)]
    edit_lock: Option<String>,
    /// Rolling edit lock in days: that many days back from today stay
    /// editable, everything earlier is locked.
    #[serde(default)]
    edit_lock_dyn: Option<i64>,
}

// The two raw settings are stored as read; combining them into the
// first editable day happens on every read in the store, so a rolling
// boundary moves with the current day (#126 review).

impl Api {
    fn new(base: Url, app_id: &str) -> Self {
        Self {
            client: crate::dav::client(),
            base,
            app_id: app_id.to_owned(),
        }
    }

    /// `GET` below the API root.
    pub(crate) fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        login: Login<'_>,
    ) -> Result<T, TrackerError> {
        let mut url = self.url(path)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        self.send(self.client.get(url), path, login)
    }

    fn url(&self, path: &str) -> Result<Url, TrackerError> {
        self.base
            .join(path)
            .map_err(|err| TrackerError::Server(err.to_string()))
    }

    /// Sends `request` with the login and application headers. 401 and 429
    /// get their own errors; a refusal carries Clockodo's own message.
    fn send<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
        path: &str,
        login: Login<'_>,
    ) -> Result<T, TrackerError> {
        let response = request
            .header("Accept", "application/json")
            .header("X-ClockodoApiUser", login.email)
            .header("X-ClockodoApiKey", login.api_key)
            .header(
                "X-Clockodo-External-Application",
                format!("{};{}", self.app_id, login.email),
            )
            .send()?;
        let status = response.status();
        let body = response.text()?;
        match status {
            status if status.is_success() => serde_json::from_str(&body)
                .map_err(|err| TrackerError::Server(format!("{path} sent {err}"))),
            StatusCode::UNAUTHORIZED => Err(TrackerError::WrongLogin),
            StatusCode::TOO_MANY_REQUESTS => Err(TrackerError::RateLimited),
            StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN | StatusCode::CONFLICT => {
                Err(TrackerError::Refused(refusal_message(&body, status)))
            }
            StatusCode::NOT_FOUND => Err(TrackerError::NotFound(refusal_message(&body, status))),
            status => Err(TrackerError::Server(format!("{path} answered {status}"))),
        }
    }

    /// Every page of an active-only list, each item as Clockodo sends it.
    fn list<T: DeserializeOwned>(
        &self,
        path: &str,
        filters: &[(&str, &str)],
        login: Login<'_>,
    ) -> Result<Vec<T>, TrackerError> {
        let mut found = Vec::new();
        for page in 1.. {
            let mut query: Vec<(&str, String)> = filters
                .iter()
                .map(|&(name, value)| (name, value.to_owned()))
                .collect();
            query.push(("items_per_page", "5000".into()));
            query.push(("page", page.to_string()));
            let reply: ListReply<T> = self.get(path, &query, login)?;
            found.extend(reply.data);
            if reply.paging.current_page >= reply.paging.count_pages {
                break;
            }
        }
        Ok(found)
    }

    /// The customers, projects, subprojects and services the user may book
    /// on now: active ones only, and no completed projects (decision #17).
    /// Clockodo already limits each list to what the user has access to
    /// (#27).
    fn pickers(&self, login: Login<'_>) -> Result<Pickers, TrackerError> {
        const ACTIVE: (&str, &str) = ("filter[active]", "true");
        const OPEN: (&str, &str) = ("filter[completed]", "false");
        Ok(Pickers {
            customers: self.list("v3/customers", &[ACTIVE], login)?,
            projects: self.list("v4/projects", &[ACTIVE, OPEN], login)?,
            subprojects: self.list("v3/subprojects", &[ACTIVE, OPEN], login)?,
            services: self.list("v4/services", &[ACTIVE], login)?,
        })
    }

    /// Every customer, including inactive ones, with its optional Clockodo
    /// palette position. Some API versions omit `color`, which is neutral.
    fn customer_colors(
        &self,
        login: Login<'_>,
    ) -> Result<Vec<StoredTimeCustomerColor>, TrackerError> {
        self.list::<RawCustomer>("v3/customers", &[], login)
            .map(|customers| {
                customers
                    .into_iter()
                    .map(|customer| StoredTimeCustomerColor {
                        customer_id: customer.id,
                        customer: customer.name,
                        clockodo_color: customer.color.filter(|color| (1..=9).contains(color)),
                        override_color: None,
                    })
                    .collect()
            })
    }

    /// `POST /v2/entries`: never retried, since it isn't idempotent.
    fn create(&self, login: Login<'_>, entry: &NewEntry<'_>) -> Result<Created, TrackerError> {
        let path = "v2/entries";
        let body =
            serde_json::to_vec(entry).map_err(|err| TrackerError::Server(err.to_string()))?;
        let request = self
            .client
            .post(self.url(path)?)
            .header("Content-Type", "application/json")
            .body(body);
        let reply: CreateReply = self.send(request, path, login)?;
        Ok(Created {
            id: reply.entry.id,
            billable: reply.entry.billable.is_some_and(|billable| billable >= 1),
        })
    }

    /// `PUT /v2/entries/{id}`: replaces the entry's fields wholesale.
    fn update(
        &self,
        login: Login<'_>,
        id: i64,
        entry: &NewEntry<'_>,
    ) -> Result<Created, TrackerError> {
        let path = format!("v2/entries/{id}");
        let body =
            serde_json::to_vec(entry).map_err(|err| TrackerError::Server(err.to_string()))?;
        let request = self
            .client
            .put(self.url(&path)?)
            .header("Content-Type", "application/json")
            .body(body);
        let reply: CreateReply = self.send(request, &path, login)?;
        Ok(Created {
            id: reply.entry.id,
            billable: reply.entry.billable.is_some_and(|billable| billable >= 1),
        })
    }

    /// Reads the current entry from the enhanced list, which includes
    /// its names and text.
    fn entry(
        &self,
        login: Login<'_>,
        user_id: i64,
        before: &StoredTimeEntry,
    ) -> Result<Option<StoredTimeEntry>, TrackerError> {
        let timestamp = |seconds| {
            Timestamp::from_second(seconds).map_err(|err| TrackerError::Server(err.to_string()))
        };
        let since = timestamp(before.since)?;
        let until = timestamp(before.until)?;
        let from = since.saturating_sub(WIDEN).unwrap_or(since);
        let to = until.saturating_add(WIDEN).unwrap_or(until);
        Ok(self
            .entries(login, user_id, from, to)?
            .into_iter()
            .find(|entry| entry.id == before.id))
    }

    /// Whether `GET /v2/entries/{id}` still finds an entry.
    fn entry_exists(&self, login: Login<'_>, id: i64) -> Result<bool, TrackerError> {
        let path = format!("v2/entries/{id}");
        match self.send::<serde_json::Value>(self.client.get(self.url(&path)?), &path, login) {
            Ok(_) => Ok(true),
            Err(TrackerError::NotFound(_)) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// `DELETE /v2/entries/{id}`.
    fn delete(&self, login: Login<'_>, id: i64) -> Result<(), TrackerError> {
        let path = format!("v2/entries/{id}");
        let _: serde_json::Value = self.send(self.client.delete(self.url(&path)?), &path, login)?;
        Ok(())
    }

    fn me(&self, login: Login<'_>) -> Result<Me, TrackerError> {
        Ok(self.get::<MeReply>("v4/users/me", &[], login)?.data)
    }

    /// The user's own Time entries Clockodo returns for `since..until`,
    /// every page of them, without lump sums or a running clock.
    fn entries(
        &self,
        login: Login<'_>,
        user_id: i64,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<StoredTimeEntry>, TrackerError> {
        let utc = |at: Timestamp| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
        let mut found = Vec::new();
        for page in 1.. {
            let reply: EntriesReply = self.get(
                "v2/entries",
                &[
                    ("time_since", utc(since)),
                    ("time_until", utc(until)),
                    ("filter[users_id]", user_id.to_string()),
                    ("enhanced_list", "1".into()),
                    ("items_per_page", "1000".into()),
                    ("page", page.to_string()),
                ],
                login,
            )?;
            for entry in reply.entries {
                if let Some(entry) = entry.time_entry()? {
                    found.push(entry);
                }
            }
            if reply.paging.current_page >= reply.paging.count_pages {
                break;
            }
        }
        Ok(found)
    }
}

#[derive(Deserialize)]
struct EntriesReply {
    paging: Paging,
    entries: Vec<RawEntry>,
}

#[derive(Deserialize)]
struct Paging {
    current_page: u32,
    count_pages: u32,
}

#[derive(Deserialize)]
struct ListReply<T> {
    paging: Paging,
    data: Vec<T>,
}

#[derive(Deserialize)]
struct RawCustomer {
    id: i64,
    name: String,
    #[serde(default, alias = "color_id")]
    color: Option<i64>,
}

/// Clockodo's refusal: `{error: {message, fields}}`, with no reason codes
/// for entries (decision #17).
#[derive(Deserialize)]
struct ErrorReply {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    message: Option<String>,
}

/// What the tracking picker offers: the user's active customers, projects,
/// subprojects and services. Read from Clockodo's field names, handed to
/// the UI in camelCase.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pickers {
    pub customers: Vec<PickCustomer>,
    pub projects: Vec<PickProject>,
    pub subprojects: Vec<PickSubproject>,
    pub services: Vec<PickService>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct PickCustomer {
    pub id: i64,
    pub name: String,
    #[serde(default, deserialize_with = "flag")]
    pub billable_default: bool,
    /// The services allowed here; empty allows every service (#17).
    #[serde(default)]
    pub service_assignments: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct PickProject {
    pub id: i64,
    #[serde(rename(deserialize = "customers_id"))]
    pub customer_id: i64,
    pub name: String,
    #[serde(default, deserialize_with = "flag")]
    pub billable_default: bool,
    #[serde(default)]
    pub service_assignments: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct PickSubproject {
    pub id: i64,
    #[serde(rename(deserialize = "projects_id"))]
    pub project_id: i64,
    pub name: String,
    #[serde(default, deserialize_with = "flag")]
    pub billable_default: bool,
    #[serde(default)]
    pub service_assignments: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickService {
    pub id: i64,
    pub name: String,
}

/// A billable default as `true`/`false` or `1`/`0`: the spec says boolean,
/// older list versions send numbers.
fn flag<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flag {
        Bool(bool),
        Number(i64),
        Null(()),
    }
    Ok(match Flag::deserialize(deserializer)? {
        Flag::Bool(flag) => flag,
        Flag::Number(number) => number >= 1,
        Flag::Null(()) => false,
    })
}

/// `POST /v2/entries`'s body for a span of work (decision #17).
#[derive(Serialize)]
pub struct NewEntry<'a> {
    pub customers_id: i64,
    pub projects_id: Option<i64>,
    pub subprojects_id: Option<i64>,
    pub services_id: i64,
    /// 1 billable, 0 not; Clockodo may decide otherwise.
    pub billable: u8,
    pub time_since: &'a str,
    pub time_until: &'a str,
    pub text: Option<&'a str>,
}

#[derive(Deserialize)]
struct CreateReply {
    entry: CreatedEntry,
}

#[derive(Deserialize)]
struct CreatedEntry {
    id: i64,
    billable: Option<i64>,
}

/// The Time entry Clockodo made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Created {
    pub id: i64,
    /// As Clockodo stored it, which may differ from what was asked.
    pub billable: bool,
}

/// One `EntryV2`, of any type: only the fields the lane reads.
#[derive(Deserialize)]
struct RawEntry {
    id: i64,
    time_since: String,
    time_until: Option<String>,
    duration: Option<i64>,
    customers_name: Option<String>,
    projects_name: Option<String>,
    services_name: Option<String>,
    text: Option<String>,
    billable: Option<i64>,
    customers_id: Option<i64>,
    projects_id: Option<i64>,
    subprojects_id: Option<i64>,
    services_id: Option<i64>,
}

impl RawEntry {
    /// The span of work, or `None` for a lump sum (an amount, with no
    /// duration) or a running clock (no end yet).
    fn time_entry(self) -> Result<Option<StoredTimeEntry>, TrackerError> {
        if self.duration.is_none() {
            return Ok(None);
        }
        let Some(until) = self.time_until else {
            return Ok(None);
        };
        let seconds = |text: &str| {
            text.parse::<Timestamp>()
                .map(|at| at.as_second())
                .map_err(|err| TrackerError::Server(format!("a Time entry's time {text:?}: {err}")))
        };
        Ok(Some(StoredTimeEntry {
            id: self.id,
            since: seconds(&self.time_since)?,
            until: seconds(&until)?,
            customer: self.customers_name.unwrap_or_default(),
            project: self.projects_name,
            service: self.services_name.unwrap_or_default(),
            text: self.text.filter(|text| !text.trim().is_empty()),
            // 1 Billable, 2 Billed; 0 not billable, -1 not available.
            billable: self.billable.is_some_and(|billable| billable >= 1),
            customer_id: self.customers_id,
            project_id: self.projects_id,
            subproject_id: self.subprojects_id,
            service_id: self.services_id,
        }))
    }
}

/// What a [`TimeTracker::refresh`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    /// No tracker, or one that needs login: Clockodo wasn't asked.
    Skipped,
    Unchanged,
    /// The cached Time entries or customer colors changed: `timeEntriesChanged`.
    Changed,
    /// Clockodo refused the key, so the tracker now needs login:
    /// `clockodoChanged`.
    LoggedOut,
}

/// How far each side of the window a refresh reads: Clockodo doesn't say
/// whether its range matches by overlap or by start (decision #26).
const WIDEN: SignedDuration = SignedDuration::from_hours(24);

/// Connects, lists and disconnects the one Time tracker, keeping its API
/// key in the keyring and only there.
pub struct TimeTracker {
    keyring: Option<Arc<CredentialStore>>,
    /// The effective app identifier: sent with every request, and the
    /// keyring service API keys are filed under — so development builds
    /// never store a key where the release app reads.
    app_id: String,
    pub(crate) api: Api,
    /// Held for a whole refresh, request and write: refreshes run one at a
    /// time, so the one written last also read Clockodo last.
    /// Also held for a whole booking or deletion, to link: one
    /// Occurrence can't be booked twice by two quick requests, and a refresh
    /// read before a booking can't write over it (dropping its entry, and
    /// with it the Occurrence's link).
    pub(crate) refreshing: Mutex<()>,
    /// The picker lists last fetched, keyed by the Clockodo user they were
    /// fetched for (#127): the booking dialog reads these without a refetch,
    /// while the pre-booking recheck always fetches fresh (and reseeds).
    /// No TTL — picker configuration changes are rare, and Clockodo's own
    /// rejection of a stale choice remains the backstop. Cleared when the
    /// tracker connects or disconnects.
    picker_cache: Mutex<Option<(i64, Pickers)>>,
    /// Serializes picker-list fetches: a warm-up in flight (#214) is the
    /// one fetch, and every other reader waits for it and rereads the
    /// cache instead of starting a duplicate.
    picker_fetch: Mutex<()>,
    /// Bumped on connect/disconnect so in-flight reads from an earlier
    /// connection cannot repopulate its caches or invalidate the new login.
    connection_generation: Mutex<u64>,
}

impl TimeTracker {
    /// `keyring` is `None` when the platform has no credential store;
    /// connecting then stops with [`TrackerError::NoKeyring`]. `app_id` is
    /// the application's configured identifier, sent with every request.
    pub fn new(keyring: Option<Arc<CredentialStore>>, base: Url, app_id: &str) -> Self {
        Self {
            keyring,
            app_id: app_id.to_owned(),
            api: Api::new(base, app_id),
            refreshing: Mutex::new(()),
            picker_cache: Mutex::new(None),
            picker_fetch: Mutex::new(()),
            connection_generation: Mutex::new(0),
        }
    }

    /// Clockodo itself, with the platform keyring `keyring` installed as
    /// the default store, if it could.
    pub fn with_default_keyring(app_id: &str) -> Self {
        Self::new(
            keyring_core::get_default_store(),
            Url::parse(API_BASE).expect("a valid URL"),
            app_id,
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
            user_name: me.name.clone(),
            needs_login: false,
            edit_lock: me.edit_lock,
            edit_lock_dyn: me.edit_lock_dyn,
        };
        // Built before anything is stored, so its failure changes nothing.
        let key_entry = entry(keyring, &self.app_id, email)?;
        let mut store = lock(store);
        let before = store.time_tracker()?;
        // A different login must not inherit the previous login's cache.
        let different_login = before.as_ref().is_none_or(|before| {
            before.user_id != connected.user_id || before.email != connected.email
        });
        // The row and the cache commit only once the key is stored: a failed
        // keyring write keeps the previous tracker and its cache.
        store.set_time_tracker_then(&connected, different_login, || {
            key_entry.set_password(api_key).map_err(TrackerError::from)
        })?;
        // The picker lists were fetched for the previous connection.
        self.invalidate_picker_cache();
        if let Some(before) = before.filter(|before| before.email != email) {
            // Best effort: the old key is unreachable from tca either way,
            // and the connection has already succeeded.
            if let Ok(old) = entry(keyring, &self.app_id, &before.email) {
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
        match entry(self.keyring()?, &self.app_id, email)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Reads the user's Time entries for `from..to` (widened a day each
    /// side) and all customers' colors from Clockodo into the local cache.
    /// A refused key marks the tracker "needs login" and keeps the cache.
    pub fn refresh(
        &self,
        store: &Mutex<Store>,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Refresh, TrackerError> {
        let _one_at_a_time = lock(&self.refreshing);
        let (tracker, generation) = {
            let store = lock(store);
            let Some(tracker) = store.time_tracker()? else {
                return Ok(Refresh::Skipped);
            };
            (tracker, *lock(&self.connection_generation))
        };
        if tracker.needs_login {
            return Ok(Refresh::Skipped);
        }
        let Some(api_key) = self.api_key(&tracker.email)? else {
            return Ok(Refresh::Skipped);
        };
        let login = Login {
            email: &tracker.email,
            api_key: &api_key,
        };
        let since = from
            .saturating_sub(WIDEN)
            .map_err(|err| TrackerError::Server(err.to_string()))?;
        let until = to
            .saturating_add(WIDEN)
            .map_err(|err| TrackerError::Server(err.to_string()))?;
        let entries = match self.api.entries(login, tracker.user_id, since, until) {
            Err(TrackerError::WrongLogin) => {
                return Ok(
                    if self.refused(store, &tracker, &api_key, Some(generation))? {
                        Refresh::LoggedOut
                    } else {
                        Refresh::Skipped
                    },
                );
            }
            other => other?,
        };
        // Customer colors are best-effort: an unavailable customer endpoint
        // must not discard a successful Time-entry refresh or its last colors.
        let customers = match self.api.customer_colors(login) {
            Ok(customers) => Some(customers),
            Err(err) => {
                eprintln!("tca: Clockodo customer colors unavailable; keeping cache: {err}");
                None
            }
        };
        let mut store = lock(store);
        // Connected anew while Clockodo answered: that answer is someone
        // else's, or older than the new connection.
        if *lock(&self.connection_generation) != generation
            || store.time_tracker()?.map(|now| now.user_id) != Some(tracker.user_id)
        {
            return Ok(Refresh::Skipped);
        }
        let mut changed =
            store.replace_time_entries(since.as_second()..until.as_second(), &entries)?;
        if let Some(customers) = customers {
            changed |= store.replace_time_customer_colors(&customers)?;
        }
        Ok(if changed {
            Refresh::Changed
        } else {
            Refresh::Unchanged
        })
    }

    /// Clockodo refused `api_key`: marks the tracker "needs login", unless
    /// it was reconnected meanwhile; then only the old key was refused.
    /// Says whether it marked it.
    fn refused(
        &self,
        store: &Mutex<Store>,
        tracker: &StoredTimeTracker,
        api_key: &str,
        generation: Option<u64>,
    ) -> Result<bool, TrackerError> {
        let store = lock(store);
        if generation.is_none_or(|generation| *lock(&self.connection_generation) == generation)
            && store.time_tracker()?.as_ref() == Some(tracker)
            && self.api_key(&tracker.email)?.as_deref() == Some(api_key)
        {
            store.set_time_tracker_needs_login(true)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Runs `call` with the connected tracker's login; a refused key marks
    /// the tracker "needs login".
    fn with_login<T>(
        &self,
        store: &Mutex<Store>,
        call: impl FnOnce(Login<'_>, &StoredTimeTracker) -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        let tracker = lock(store)
            .time_tracker()?
            .filter(|tracker| !tracker.needs_login)
            .ok_or(TrackerError::NeedsLogin)?;
        let api_key = self
            .api_key(&tracker.email)?
            .ok_or(TrackerError::NeedsLogin)?;
        let login = Login {
            email: &tracker.email,
            api_key: &api_key,
        };
        match call(login, &tracker) {
            Err(TrackerError::WrongLogin) => {
                self.refused(store, &tracker, &api_key, None)?;
                Err(TrackerError::NeedsLogin)
            }
            other => other,
        }
    }

    /// The customers, projects, subprojects and services to book on: the
    /// lists cached for the connected user when they were fetched, else
    /// fetched now (and cached). Display and preselection read these; the
    /// pre-booking recheck uses [`Self::fresh_pickers`] instead.
    pub fn pickers(&self, store: &Mutex<Store>) -> Result<Pickers, TrackerError> {
        if let Some(cached) = self.cached_pickers(store)? {
            return Ok(cached);
        }
        // One fetch at a time (#214): whoever waits behind a warm-up
        // rereads the cache it filled instead of fetching again.
        let _one_fetch = lock(&self.picker_fetch);
        loop {
            if let Some(cached) = self.cached_pickers(store)? {
                return Ok(cached);
            }
            let started = *lock(&self.connection_generation);
            match self.fetch_pickers(store) {
                Ok((generation, user_id, fetched)) => {
                    if self.seed_picker_cache(store, generation, user_id, &fetched) {
                        return Ok(fetched);
                    }
                }
                // The previous login's key was refused while the login was
                // replaced (#214 review): that is not the new connection's
                // refusal, so ask again for the login that replaced it.
                Err(TrackerError::NeedsLogin) if *lock(&self.connection_generation) != started => {}
                Err(err) => return Err(err),
            }
            // Replaced or disconnected while Clockodo answered: what was
            // fetched is the previous login's and must not be shown for
            // the current one. Fetch again for whoever is connected now
            // (or fail as needs-login when nobody is).
        }
    }

    /// The picker lists fetched fresh from Clockodo, reseeding the cache —
    /// unless the cache was cleared while the fetch was in flight, in
    /// which case what was fetched belongs to the previous connection.
    /// Callers that must not act on a replaced login check the
    /// connection generation themselves (#126 review).
    pub fn fresh_pickers(&self, store: &Mutex<Store>) -> Result<Pickers, TrackerError> {
        let _one_fetch = lock(&self.picker_fetch);
        let (generation, user_id, fetched) = self.fetch_pickers(store)?;
        self.seed_picker_cache(store, generation, user_id, &fetched);
        Ok(fetched)
    }

    /// Caches `fetched` for `user_id` unless the connection changed
    /// since the fetch started, saying whether it cached. The store is
    /// read first and held across the generation check and the write,
    /// in `connect`/`disconnect`'s lock order: they replace the stored
    /// tracker before bumping the generation, so a fetch for the
    /// previous login can't seed after the new one is stored, and an
    /// invalidation racing the fetch either lands first (and this
    /// refuses) or waits and then clears what was seeded.
    fn seed_picker_cache(
        &self,
        store: &Mutex<Store>,
        generation: u64,
        user_id: i64,
        fetched: &Pickers,
    ) -> bool {
        let store = lock(store);
        if !store.time_tracker().is_ok_and(|now| {
            now.is_some_and(|tracker| !tracker.needs_login && tracker.user_id == user_id)
        }) {
            return false;
        }
        if *lock(&self.connection_generation) != generation {
            return false;
        }
        *lock(&self.picker_cache) = Some((user_id, fetched.clone()));
        true
    }

    /// The cached picker lists, when they were fetched for the connected
    /// user and that user does not need login again.
    fn cached_pickers(&self, store: &Mutex<Store>) -> Result<Option<Pickers>, TrackerError> {
        let current = lock(store).time_tracker()?;
        Ok(lock(&self.picker_cache)
            .as_ref()
            .filter(|(user_id, _)| {
                current
                    .as_ref()
                    .is_some_and(|tracker| !tracker.needs_login && tracker.user_id == *user_id)
            })
            .map(|(_, cached)| cached.clone()))
    }

    /// One picker-list fetch under the connected login, with the
    /// connection generation it started in. The caller holds
    /// [`Self::picker_fetch`].
    fn fetch_pickers(&self, store: &Mutex<Store>) -> Result<(u64, i64, Pickers), TrackerError> {
        let generation = *lock(&self.connection_generation);
        let fetched = self.with_login(store, |login, tracker| {
            self.api
                .pickers(login)
                .map(|lists| (tracker.user_id, lists))
        })?;
        Ok((generation, fetched.0, fetched.1))
    }

    pub(crate) fn connection_generation(&self) -> u64 {
        *lock(&self.connection_generation)
    }

    /// Drops the cached picker lists and invalidates fetches in flight.
    /// The generation moves first, so a fetch seeding concurrently
    /// either refuses against the new generation or is cleared here.
    fn invalidate_picker_cache(&self) {
        *lock(&self.connection_generation) += 1;
        *lock(&self.picker_cache) = None;
    }

    /// Populates the picker cache if it is empty, so the booking dialog
    /// preselects without fetching (#127). Best effort: a failure (no login,
    /// Clockodo unreachable) leaves the dialog to fetch on open as before.
    pub fn prefetch_pickers(&self, store: &Mutex<Store>) -> Result<(), TrackerError> {
        self.pickers(store)?;
        Ok(())
    }

    /// Books `entry` once. Its POST isn't idempotent, so an unanswered one
    /// is never sent again: tca reads the span back instead and takes an
    /// entry there that Clockodo didn't list just before the POST as the
    /// booking (decision #26). Unconfirmed either way, it is
    /// [`TrackerError::Uncertain`]. Answers with the Clockodo user it
    /// booked as.
    pub fn create(
        &self,
        store: &Mutex<Store>,
        entry: &NewEntry<'_>,
    ) -> Result<(Created, i64), TrackerError> {
        let span = |text: &str| {
            text.parse::<Timestamp>()
                .map_err(|err| TrackerError::Server(format!("{text:?}: {err}")))
        };
        let (since, until) = (span(entry.time_since)?, span(entry.time_until)?);
        let (from, to) = (
            since.saturating_sub(WIDEN).unwrap_or(since),
            until.saturating_add(WIDEN).unwrap_or(until),
        );
        self.with_login(store, |login, tracker| {
            self.create_as(login, tracker, entry, (since, until), (from, to))
                .map(|created| (created, tracker.user_id))
        })
    }

    /// [`TimeTracker::create`] once logged in as `tracker`.
    fn create_as(
        &self,
        login: Login<'_>,
        tracker: &StoredTimeTracker,
        entry: &NewEntry<'_>,
        (since, until): (Timestamp, Timestamp),
        (from, to): (Timestamp, Timestamp),
    ) -> Result<Created, TrackerError> {
        {
            // What is there before the POST, from Clockodo itself: the
            // cache may not cover this span.
            let known: Vec<i64> = self
                .api
                .entries(login, tracker.user_id, from, to)?
                .into_iter()
                .map(|before| before.id)
                .collect();
            let lost = match self.api.create(login, entry) {
                Err(TrackerError::Unreachable(what) | TrackerError::Server(what)) => what,
                other => return other,
            };
            let found = self
                .api
                .entries(login, tracker.user_id, from, to)
                .map_err(|_| TrackerError::Uncertain(lost.clone()))?;
            found
                .into_iter()
                .find(|made| {
                    !known.contains(&made.id)
                        && made.since == since.as_second()
                        && made.until == until.as_second()
                        && made.text.as_deref() == entry.text
                })
                .map(|made| Created {
                    id: made.id,
                    billable: made.billable,
                })
                .ok_or(TrackerError::Unreachable(lost))
        }
    }

    /// Replaces Time entry `id`'s fields once (#126). A PUT whose answer
    /// is lost is never blindly resent: the span is read back and the
    /// entry there, if it now matches what was sent, is the edit;
    /// unconfirmed either way, [`TrackerError::Uncertain`].
    pub fn update(
        &self,
        store: &Mutex<Store>,
        id: i64,
        entry: &NewEntry<'_>,
        before: &StoredTimeEntry,
    ) -> Result<(Created, i64), TrackerError> {
        let span = |text: &str| {
            text.parse::<Timestamp>()
                .map_err(|err| TrackerError::Server(format!("{text:?}: {err}")))
        };
        let (since, until) = (span(entry.time_since)?, span(entry.time_until)?);
        let (from, to) = (
            since.saturating_sub(WIDEN).unwrap_or(since),
            until.saturating_add(WIDEN).unwrap_or(until),
        );
        self.with_login(store, |login, tracker| {
            match self.api.entry(login, tracker.user_id, before) {
                Ok(Some(live)) if live != *before => {
                    reconcile_if_same_user(store, tracker.user_id, id, Some(&live))?;
                    return Err(TrackerError::Stale(
                        "this Time entry changed in Clockodo since it was loaded; refresh and try again"
                            .into(),
                    ))
                }
                Ok(None) => {
                    reconcile_if_same_user(store, tracker.user_id, id, None)?;
                    return Err(TrackerError::Stale(
                        "this Time entry changed in Clockodo since it was loaded; refresh and try again"
                            .into(),
                    ))
                }
                Ok(Some(_)) => {}
                Err(TrackerError::NotFound(message)) => {
                    reconcile_if_same_user(store, tracker.user_id, id, None)?;
                    return Err(TrackerError::Stale(format!(
                        "this Time entry changed in Clockodo since it was loaded: {message}"
                    )));
                }
                Err(err) => return Err(err),
            }
            let lost = match self.api.update(login, id, entry) {
                Ok(created) => return Ok((created, tracker.user_id)),
                Err(TrackerError::Unreachable(what) | TrackerError::Server(what)) => what,
                Err(err) => return Err(err),
            };
            let found = self
                .api
                .entries(login, tracker.user_id, from, to)
                .map_err(|_| TrackerError::Uncertain(lost.clone()))?;
            found
                .into_iter()
                .find(|edited| {
                    // Every field that was sent must read back: matching
                    // only the span would pass the pre-edit entry when
                    // the PUT never landed.
                    edited.id == id
                        && edited.since == since.as_second()
                        && edited.until == until.as_second()
                        && edited.text.as_deref() == entry.text
                        && edited.customer_id == Some(entry.customers_id)
                        && edited.project_id == entry.projects_id
                        && edited.subproject_id == entry.subprojects_id
                        && edited.service_id == Some(entry.services_id)
                        && edited.billable == (entry.billable >= 1)
                })
                .map(|edited| {
                    (
                        Created {
                            id: edited.id,
                            billable: edited.billable,
                        },
                        tracker.user_id,
                    )
                })
                .ok_or(TrackerError::Uncertain(lost))
        })
    }

    /// Re-reads `from..to` from Clockodo into the cache: the reconcile
    /// a created-but-unrecorded entry takes instead of a second POST.
    pub fn adopt(
        &self,
        store: &Mutex<Store>,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<(), TrackerError> {
        self.with_login(store, |login, tracker| {
            let entries = self.api.entries(login, tracker.user_id, from, to)?;
            lock(store).replace_time_entries(from.as_second()..to.as_second(), &entries)?;
            Ok(())
        })
    }
    /// Whether entry `id` still exists in Clockodo, fetched by id
    /// under the login that sent the DELETE (#126 review): a span
    /// listing could miss an entry another client moved.
    pub fn entry_exists(&self, store: &Mutex<Store>, id: i64) -> Result<bool, TrackerError> {
        self.with_login(store, |login, _| self.api.entry_exists(login, id))
    }

    /// Deletes the Time entry `id` in Clockodo, answering with the user
    /// whose login sent the DELETE (the reconnect check's baseline) —
    /// or, when the answer was lost, that same user with `deleted` as
    /// [`TrackerError::Uncertain`](TrackerError::Uncertain)'s payload
    /// already reconciled: the entry is gone, verified by id under the
    /// DELETE's own login (#126 review).
    pub fn delete(&self, store: &Mutex<Store>, id: i64) -> Result<(bool, i64), TrackerError> {
        self.with_login(store, |login, tracker| {
            match self.api.delete(login, id) {
                Ok(()) => Ok((true, tracker.user_id)),
                Err(TrackerError::Unreachable(what) | TrackerError::Server(what)) => {
                    // Lost answer: the DELETE may have landed. Verify by
                    // id under this same login before reporting either way.
                    match self.api.entry_exists(login, id) {
                        Ok(false) => Ok((true, tracker.user_id)),
                        Ok(true) => Err(TrackerError::Unreachable(what)),
                        Err(_) => Err(TrackerError::Uncertain(what)),
                    }
                }
                Err(err) => Err(err),
            }
        })
    }

    /// Forgets the Time tracker and its API key. The key goes first, so a
    /// keyring failure leaves the tracker whole to retry.
    pub fn disconnect(&self, store: &Mutex<Store>) -> Result<(), TrackerError> {
        let mut store = lock(store);
        let Some(tracker) = store.time_tracker()? else {
            return Ok(());
        };
        match entry(self.keyring()?, &self.app_id, &tracker.email)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => {}
            Err(err) => return Err(err.into()),
        }
        store.remove_time_tracker()?;
        self.invalidate_picker_cache();
        Ok(())
    }

    fn keyring(&self) -> Result<&Arc<CredentialStore>, TrackerError> {
        self.keyring.as_ref().ok_or(TrackerError::NoKeyring)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn reconcile_if_same_user(
    store: &Mutex<Store>,
    user_id: i64,
    entry_id: i64,
    live: Option<&StoredTimeEntry>,
) -> Result<(), TrackerError> {
    let mut store = lock(store);
    if store.time_tracker()?.map(|tracker| tracker.user_id) == Some(user_id) {
        if let Some(live) = live {
            store.record_update(live)?;
        } else {
            store.remove_time_entry(entry_id)?;
        }
    }
    Ok(())
}

/// The API key's keyring entry; `clockodo:` keeps it apart from Accounts.
fn entry(keyring: &Arc<CredentialStore>, app_id: &str, email: &str) -> Result<Entry, TrackerError> {
    Ok(keyring.build(app_id, &format!("clockodo:{email}"), None)?)
}
