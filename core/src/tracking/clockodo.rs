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
    sync::{Arc, Mutex},
};

use jiff::{SignedDuration, Timestamp};
use keyring_core::{CredentialStore, Entry};
use reqwest::{
    StatusCode,
    blocking::{Client, RequestBuilder},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use url::Url;

use crate::{
    logging::{Category, Level, Operation, Record, Sanitized},
    mutex::lock,
    store::{Store, StoreError},
    tracking::store::{
        StoredAbsence, StoredNonbusinessDay, StoredTargetHours, StoredTimeCustomerColor,
        StoredTimeEntry, StoredTimeTracker, TargetSchedule,
    },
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
    /// Clockodo refused an Absence with a typed 422 (#128), already
    /// mapped to plain language; `colliding` holds the ids of the
    /// Absences it collided with, when it said.
    AbsenceRefused {
        message: String,
        colliding: Vec<i64>,
    },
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
            Self::AbsenceRefused { message, .. } => f.write_str(message),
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

/// A non-success answer all calls understand: 401 and 429 get their own
/// errors, a refusal carries Clockodo's own message.
fn refused(status: StatusCode, body: &str, path: &str) -> TrackerError {
    match status {
        StatusCode::UNAUTHORIZED => TrackerError::WrongLogin,
        StatusCode::TOO_MANY_REQUESTS => TrackerError::RateLimited,
        StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN | StatusCode::CONFLICT => {
            TrackerError::Refused(refusal_message(body, status))
        }
        StatusCode::NOT_FOUND => TrackerError::NotFound(refusal_message(body, status)),
        status => TrackerError::Server(format!("{path} answered {status}")),
    }
}

/// One typed Absence refusal (422, #128): Clockodo sends
/// `{errors: [{error: {type, message, path, details}}]}`; a flat
/// `{error: {…}}` or listed `{errors: [{…}]}` reads the same way.
#[derive(Deserialize)]
struct AbsenceErrorEntry {
    #[serde(rename = "type", default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    details: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AbsenceErrorEnvelope {
    Wrapped { error: AbsenceErrorEntry },
    Flat(AbsenceErrorEntry),
}

/// The three shapes an Absence refusal body comes in: the documented
/// list, or one error flat or wrapped.
#[derive(Deserialize)]
#[serde(untagged)]
enum AbsenceErrorReply {
    Listed { errors: Vec<AbsenceErrorEnvelope> },
    Single { error: AbsenceErrorEntry },
    Flat(AbsenceErrorEntry),
}

/// Friendly names for Clockodo's Absence field names (#128).
fn absence_field(name: &str) -> String {
    match name {
        "date_since" => "start date".into(),
        "date_until" => "end date".into(),
        "half_day" => "half day".into(),
        "count_hours" => "hours".into(),
        "sick_note" => "sick note".into(),
        "note" => "note".into(),
        "public_note" => "public note".into(),
        "type" => "type".into(),
        other => other.replace('_', " "),
    }
}

/// The field names a `FieldsShouldBeEmpty` refusal carries, as Clockodo
/// sends them: a list of names, a `fields` list, or an object's keys.
fn refusal_fields(details: Option<&serde_json::Value>) -> Vec<String> {
    fn names(value: &serde_json::Value) -> Vec<String> {
        match value {
            serde_json::Value::Array(items) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
            serde_json::Value::Object(map) => match map.get("fields") {
                Some(fields) => names(fields),
                None => map.keys().cloned().collect(),
            },
            _ => Vec::new(),
        }
    }
    details.map(names).unwrap_or_default()
}

/// A 422 body as a plain-language Absence refusal (#128, story 21): the
/// documented codes map to messages naming the field to change; an
/// unknown code keeps Clockodo's own message rather than a raw payload.
fn absence_refusal(body: &str, status: reqwest::StatusCode) -> TrackerError {
    let unwrap = |envelope: AbsenceErrorEnvelope| match envelope {
        AbsenceErrorEnvelope::Wrapped { error } => error,
        AbsenceErrorEnvelope::Flat(error) => error,
    };
    let entries: Vec<AbsenceErrorEntry> = match serde_json::from_str::<AbsenceErrorReply>(body) {
        Ok(AbsenceErrorReply::Listed { errors }) => errors.into_iter().map(unwrap).collect(),
        Ok(AbsenceErrorReply::Single { error }) => vec![error],
        Ok(AbsenceErrorReply::Flat(error)) => vec![error],
        Err(_) => Vec::new(),
    };
    let Some(entry) = entries.into_iter().find(|entry| entry.code.is_some()) else {
        return TrackerError::AbsenceRefused {
            message: format!("Clockodo refused this Absence ({status})"),
            colliding: Vec::new(),
        };
    };
    let colliding: Vec<i64> = entry
        .details
        .as_ref()
        .and_then(|details| details.get("colliding_absences"))
        .and_then(|ids| serde_json::from_value(ids.clone()).ok())
        .unwrap_or_default();
    let message = match entry.code.as_deref() {
        Some("AbsenceCollision") => "An Absence already covers part of this span".to_string(),
        Some("HalfDayAbsenceTooLong") => {
            "A half-day Absence can only cover a single day".to_string()
        }
        Some("UntilMustBeInSameYear") => {
            "The end date must be in the same calendar year as the start date; \
             book each year separately"
                .to_string()
        }
        Some("UntilBeforeSinceIsForbidden") => "The end date is before the start date".to_string(),
        Some("FieldsShouldBeEmpty") => {
            let fields = refusal_fields(entry.details.as_ref());
            if fields.is_empty() {
                "Some fields are not accepted for this Absence type".to_string()
            } else {
                format!(
                    "Clockodo does not accept {} for this Absence type",
                    fields
                        .iter()
                        .map(|f| absence_field(f))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        Some("StatusIsForbidden") => {
            "Clockodo does not allow this Absence for your login".to_string()
        }
        Some("CannotManageAbsencesOfUser") => {
            "Clockodo would not let tca book this Absence for the connected login".to_string()
        }
        Some("AbsenceHasToBeDeclined") => {
            "This Absence has to be declined in Clockodo before it can be deleted there".to_string()
        }
        Some("Empty") => match entry.path.as_deref() {
            Some(path) if !path.is_empty() => {
                format!("The {} is missing", absence_field(path))
            }
            _ => "A required field is empty".to_string(),
        },
        _ => entry
            .message
            .filter(|message| !message.trim().is_empty())
            .unwrap_or_else(|| "Clockodo refused this Absence".to_string()),
    };
    TrackerError::AbsenceRefused { message, colliding }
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
            client: crate::http::client(),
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

    /// Sends `request` with the login and application headers and reads
    /// its whole answer, status and body, for callers that interpret some
    /// statuses themselves (the Absence 422, #128).
    fn exchange(
        &self,
        request: RequestBuilder,
        login: Login<'_>,
    ) -> Result<(StatusCode, String), TrackerError> {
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
        Ok((status, body))
    }

    /// Sends `request` with the login and application headers. 401 and 429
    /// get their own errors; a refusal carries Clockodo's own message.
    fn send<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
        path: &str,
        login: Login<'_>,
    ) -> Result<T, TrackerError> {
        let (status, body) = self.exchange(request, login)?;
        if status.is_success() {
            return serde_json::from_str(&body)
                .map_err(|err| TrackerError::Server(format!("{path} sent {err}")));
        }
        Err(refused(status, &body, path))
    }

    /// Every page of an active-only list, each item as Clockodo sends it.
    fn list<T: DeserializeOwned>(
        &self,
        path: &str,
        filters: &[(&str, &str)],
        login: Login<'_>,
    ) -> Result<Vec<T>, TrackerError> {
        self.pages(path, filters, 5000, login)
    }

    /// Every page of a list, `per_page` items at a time: endpoints differ in
    /// the most they allow.
    fn pages<T: DeserializeOwned>(
        &self,
        path: &str,
        filters: &[(&str, &str)],
        per_page: u32,
        login: Login<'_>,
    ) -> Result<Vec<T>, TrackerError> {
        let mut found = Vec::new();
        for page in 1.. {
            let mut query: Vec<(&str, String)> = filters
                .iter()
                .map(|&(name, value)| (name, value.to_owned()))
                .collect();
            query.push(("items_per_page", per_page.to_string()));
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
        fn listed<R, T: From<R>>(rows: Vec<R>) -> Vec<T> {
            rows.into_iter().map(T::from).collect()
        }
        Ok(Pickers {
            customers: listed::<RawPickCustomer, PickCustomer>(self.list(
                "v3/customers",
                &[ACTIVE],
                login,
            )?),
            projects: listed::<RawPickProject, PickProject>(self.list(
                "v4/projects",
                &[ACTIVE, OPEN],
                login,
            )?),
            subprojects: listed::<RawPickSubproject, PickSubproject>(self.list(
                "v3/subprojects",
                &[ACTIVE, OPEN],
                login,
            )?),
            services: listed::<RawPickService, PickService>(self.list(
                "v4/services",
                &[ACTIVE],
                login,
            )?),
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
        let (from, to) = around(before)?;
        Ok(self
            .entries(login, user_id, from, to)?
            .into_iter()
            .find(|entry| entry.id == before.id))
    }

    /// What became of an entry last seen as `before`.
    fn live(
        &self,
        login: Login<'_>,
        user_id: i64,
        before: &StoredTimeEntry,
    ) -> Result<Live, TrackerError> {
        let (from, to) = around(before)?;
        let found = self
            .raw_entries(login, user_id, from, to)?
            .into_iter()
            .find(|entry| entry.id == before.id);
        match found {
            Some(raw) => {
                let billed = raw.billable == Some(BILLED);
                let since = raw.started();
                Ok(raw.time_entry()?.map_or(
                    Live::Elsewhere {
                        billed,
                        since,
                        entry: None,
                    },
                    |entry| Live::There { entry, billed },
                ))
            }
            None => self.elsewhere(login, before.id),
        }
    }

    /// Whether `GET /v2/entries/{id}` still finds an entry.
    fn entry_exists(&self, login: Login<'_>, id: i64) -> Result<bool, TrackerError> {
        Ok(!matches!(self.elsewhere(login, id)?, Live::Gone))
    }

    /// The entry `GET /v2/entries/{id}` finds, wherever it is.
    fn elsewhere(&self, login: Login<'_>, id: i64) -> Result<Live, TrackerError> {
        let path = format!("v2/entries/{id}");
        match self.send::<serde_json::Value>(self.client.get(self.url(&path)?), &path, login) {
            Ok(mut reply) => {
                let found = reply["entry"].take();
                let billed = found["billable"] == BILLED;
                let raw = serde_json::from_value::<RawEntry>(found).ok();
                Ok(Live::Elsewhere {
                    billed,
                    since: raw.as_ref().and_then(RawEntry::started),
                    entry: raw.and_then(|raw| raw.time_entry().ok().flatten()),
                })
            }
            Err(TrackerError::NotFound(_)) => Ok(Live::Gone),
            Err(err) => Err(err),
        }
    }

    /// `DELETE /v2/entries/{id}`.
    fn delete(&self, login: Login<'_>, id: i64) -> Result<(), TrackerError> {
        let path = format!("v2/entries/{id}");
        let _: serde_json::Value = self.send(self.client.delete(self.url(&path)?), &path, login)?;
        Ok(())
    }

    /// The user's own Absences starting in `years` (#128): Clockodo
    /// filters by start year only, so tca asks per year and keeps the
    /// ones overlapping its window at read time. Other users' Absences
    /// are never asked for, and any the answer still carries are
    /// dropped here.
    fn absences(
        &self,
        login: Login<'_>,
        user_id: i64,
        years: &[i64],
    ) -> Result<Vec<StoredAbsence>, TrackerError> {
        let mut found = Vec::new();
        for year in years {
            let reply: AbsencesReply = self.get(
                "v4/absences",
                &[
                    ("filter[users_id]", user_id.to_string()),
                    ("filter[year]", year.to_string()),
                ],
                login,
            )?;
            for raw in reply.data {
                if raw.users_id == user_id
                    && let Some(absence) = raw.absence()
                {
                    found.push(absence);
                }
            }
        }
        found.sort_by(|a, b| a.since.cmp(&b.since).then(a.id.cmp(&b.id)));
        found.dedup_by(|a, b| a.id == b.id);
        Ok(found)
    }

    /// The user's own Nonbusiness days in `years` (#600), every page of
    /// each. Clockodo resolves a recurring day to its date in the year
    /// asked for. Another user's days, or another year's, are dropped: the
    /// cache is replaced for exactly these years.
    fn nonbusiness_days(
        &self,
        login: Login<'_>,
        user_id: i64,
        years: &[i64],
    ) -> Result<Vec<StoredNonbusinessDay>, TrackerError> {
        let mut found = Vec::new();
        for year in years {
            let of_year = format!("{year:04}-");
            let users: Vec<RawUsersNonbusinessDays> = self.pages(
                "v2/usersNonbusinessDays",
                &[
                    ("filter[users_id]", &user_id.to_string()),
                    ("year", &year.to_string()),
                ],
                100,
                login,
            )?;
            found.extend(
                users
                    .into_iter()
                    .filter(|user| user.users_id == user_id)
                    .flat_map(|user| user.days)
                    .filter(|day| day.evaluated_date.starts_with(&of_year))
                    .map(|day| StoredNonbusinessDay {
                        id: day.id,
                        date: day.evaluated_date,
                        name: day.name,
                        half_day: day.half_day,
                    }),
            );
        }
        found.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
        found.dedup_by(|a, b| a.date == b.date && a.id == b.id);
        Ok(found)
    }

    /// The user's own target-hour settings (#601): every row, whatever its
    /// validity. Another user's rows are dropped.
    fn target_hours(
        &self,
        login: Login<'_>,
        user_id: i64,
    ) -> Result<Vec<StoredTargetHours>, TrackerError> {
        let reply: TargetHoursReply =
            self.get("targethours", &[("users_id", user_id.to_string())], login)?;
        Ok(reply
            .targethours
            .into_iter()
            .filter(|row| row.users_id == user_id)
            .map(RawTargetHours::stored)
            .collect())
    }

    /// `POST /v4/absences`: never retried, since it isn't idempotent.
    /// The approval status is never sent — Clockodo assigns it (#128).
    fn create_absence(
        &self,
        login: Login<'_>,
        user_id: i64,
        absence: &NewAbsence,
    ) -> Result<StoredAbsence, TrackerError> {
        let path = "v4/absences";
        let body = serde_json::to_vec(&absence.wire(user_id))
            .map_err(|err| TrackerError::Server(err.to_string()))?;
        let request = self
            .client
            .post(self.url(path)?)
            .header("Content-Type", "application/json")
            .body(body);
        // Only here is a 422 read as a typed Absence refusal (#128): other
        // calls keep the generic refusal of `refused`.
        let (status, body) = self.exchange(request, login)?;
        if status == StatusCode::UNPROCESSABLE_ENTITY {
            return Err(absence_refusal(&body, status));
        }
        if !status.is_success() {
            return Err(refused(status, &body, path));
        }
        let reply: AbsenceReply = serde_json::from_str(&body)
            .map_err(|err| TrackerError::Server(format!("{path} sent {err}")))?;
        reply
            .data
            .absence()
            .ok_or_else(|| TrackerError::Server(format!("{path} answered without a type")))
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
        let raw = self.raw_entries(login, user_id, since, until)?;
        raw.into_iter()
            .filter_map(|entry| entry.time_entry().transpose())
            .collect()
    }

    fn raw_entries(
        &self,
        login: Login<'_>,
        user_id: i64,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<RawEntry>, TrackerError> {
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
            found.extend(reply.entries);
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
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pickers {
    pub customers: Vec<PickCustomer>,
    pub projects: Vec<PickProject>,
    pub subprojects: Vec<PickSubproject>,
    pub services: Vec<PickService>,
}

/// One picker row as the UI gets it. Serialization only: Clockodo's reply is
/// read by the raw types below, so the IPC shape never inherits their names.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickCustomer {
    pub id: i64,
    pub name: String,
    pub billable_default: bool,
    /// The services allowed here; empty allows every service (#17).
    pub service_assignments: Vec<i64>,
}

#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickProject {
    pub id: i64,
    pub customer_id: i64,
    pub name: String,
    pub billable_default: bool,
    pub service_assignments: Vec<i64>,
}

#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickSubproject {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub billable_default: bool,
    pub service_assignments: Vec<i64>,
}

#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickService {
    pub id: i64,
    pub name: String,
}

/// Clockodo's own customer row, as its list endpoint sends it.
#[derive(Deserialize)]
struct RawPickCustomer {
    id: i64,
    name: String,
    #[serde(default, deserialize_with = "flag")]
    billable_default: bool,
    #[serde(default)]
    service_assignments: Vec<i64>,
}

#[derive(Deserialize)]
struct RawPickProject {
    id: i64,
    #[serde(rename = "customers_id")]
    customer_id: i64,
    name: String,
    #[serde(default, deserialize_with = "flag")]
    billable_default: bool,
    #[serde(default)]
    service_assignments: Vec<i64>,
}

#[derive(Deserialize)]
struct RawPickSubproject {
    id: i64,
    #[serde(rename = "projects_id")]
    project_id: i64,
    name: String,
    #[serde(default, deserialize_with = "flag")]
    billable_default: bool,
    #[serde(default)]
    service_assignments: Vec<i64>,
}

#[derive(Deserialize)]
struct RawPickService {
    id: i64,
    name: String,
}

impl From<RawPickCustomer> for PickCustomer {
    fn from(raw: RawPickCustomer) -> Self {
        Self {
            id: raw.id,
            name: raw.name,
            billable_default: raw.billable_default,
            service_assignments: raw.service_assignments,
        }
    }
}

impl From<RawPickProject> for PickProject {
    fn from(raw: RawPickProject) -> Self {
        Self {
            id: raw.id,
            customer_id: raw.customer_id,
            name: raw.name,
            billable_default: raw.billable_default,
            service_assignments: raw.service_assignments,
        }
    }
}

impl From<RawPickSubproject> for PickSubproject {
    fn from(raw: RawPickSubproject) -> Self {
        Self {
            id: raw.id,
            project_id: raw.project_id,
            name: raw.name,
            billable_default: raw.billable_default,
            service_assignments: raw.service_assignments,
        }
    }
}

impl From<RawPickService> for PickService {
    fn from(raw: RawPickService) -> Self {
        Self {
            id: raw.id,
            name: raw.name,
        }
    }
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

/// Clockodo's fixed AbsenceType facts tca reads (the spec's enum 1–15,
/// #128): the overtime reduction is the one hour-based type, and a sick
/// note may only be recorded for a sick day or a sick day of a child.
pub const OVERTIME_REDUCTION: i64 = 3;
/// Home office and work out of office are recorded on days the user does
/// work: they never block a booking (#268).
pub const HOME_OFFICE: i64 = 8;
pub const WORK_OUT_OF_OFFICE: i64 = 9;
/// Every type Clockodo defines: all are offered, unfiltered.
pub const ABSENCE_TYPES: std::ops::RangeInclusive<i64> = 1..=15;

pub fn is_hour_based(absence_type: i64) -> bool {
    absence_type == OVERTIME_REDUCTION
}

/// An Absence type's name, as the UI shows it (#268): one set of words
/// for the picker, the overlay and a core refusal.
pub fn absence_type_label(absence_type: i64) -> &'static str {
    match absence_type {
        1 => "Holiday from quota",
        2 => "Special leave",
        3 => "Reduction of overtime",
        4 => "Sick day",
        5 => "Sick day of a child",
        6 => "School / further education",
        7 => "Maternity protection",
        8 => "Home office",
        9 => "Work out of office",
        10 => "Special leave (unpaid)",
        11 => "Sick day (unpaid)",
        12 => "Sick day of a child (unpaid)",
        13 => "Quarantine",
        14 => "Military / alternative service",
        15 => "Sick day (sickness benefit)",
        _ => "Absence",
    }
}

/// Whether this Absence stands in the way of working (#268): enquired or
/// approved, any type but home office and work out of office, and covering
/// whole days: Clockodo doesn't say which half a half day takes off
/// (#614), nor when the hours of an overtime reduction fall. One policy for
/// the core's refusal and the UI's overlay.
pub fn absence_blocks_work(absence: &StoredAbsence) -> bool {
    let standing = !matches!(absence.status, 2..=4);
    standing
        && absence.absence_type != HOME_OFFICE
        && absence.absence_type != WORK_OUT_OF_OFFICE
        && !absence.half_day
        && !is_hour_based(absence.absence_type)
        && absence.count_hours.is_none()
}

/// The years an Absence read for `since..until` asks for: every year the
/// window touches and the one before, since Clockodo filters by the year an
/// Absence starts in and one from last year can run into this one (#268).
pub fn absence_years(since: Timestamp, until: Timestamp) -> Vec<i64> {
    (utc_year(since).saturating_sub(1)..=utc_year(until)).collect()
}

/// What a read beside the Time entries answered, or `None` after recording
/// its failure as `operation`: the refresh goes on and the cache keeps the
/// last answer.
fn best_effort<T>(operation: &'static str, answer: Result<T, TrackerError>) -> Option<T> {
    answer
        .inspect_err(|err| {
            Record::new(Level::Warn, Category::Tracking, Operation::new(operation))
                .with_error(err)
                .emit();
        })
        .ok()
}

fn utc_year(at: Timestamp) -> i64 {
    at.strftime("%Y").to_string().parse().unwrap_or_default()
}

pub fn allows_sick_note(absence_type: i64) -> bool {
    matches!(absence_type, 4 | 5)
}

/// `POST /v4/absences`'s fields for one booking (#128), already
/// validated and normalized by the tracking layer: plain calendar
/// dates, `until` absent for a single day. The half-day flag travels
/// only when set (never for the hour-based overtime reduction), and a
/// sick note only where the type allows one; no status is ever sent.
#[derive(Clone, Debug, PartialEq)]
pub struct NewAbsence {
    pub since: String,
    pub until: Option<String>,
    pub absence_type: i64,
    pub half_day: bool,
    pub count_hours: Option<f64>,
    pub sick_note: bool,
    /// The private note: only the user and absence admins see it.
    pub note: Option<String>,
    /// The note co-workers see.
    pub public_note: Option<String>,
}

impl NewAbsence {
    /// The end date as stored: the start date for a single day.
    fn resolved_until(&self) -> &str {
        self.until.as_deref().unwrap_or(&self.since)
    }

    /// Whether `stored` is this booking read back (#128): every field
    /// that was sent must match, as with a re-read Time entry.
    fn matches(&self, stored: &StoredAbsence) -> bool {
        let note = |note: &Option<String>| {
            note.as_deref()
                .map(str::trim)
                .filter(|note| !note.is_empty())
                .map(str::to_owned)
        };
        let sent_note = note(&self.note);
        let stored_note = note(&stored.note);
        let sent_public = note(&self.public_note);
        let stored_public = note(&stored.public_note);
        stored.since == self.since
            && stored.until == self.resolved_until()
            && stored.absence_type == self.absence_type
            && stored.half_day == self.half_day
            && stored.count_hours == self.count_hours
            && stored.sick_note.unwrap_or(false) == self.sick_note
            && stored_note == sent_note
            && stored_public == sent_public
    }

    fn wire(&self, user_id: i64) -> AbsenceWire<'_> {
        AbsenceWire {
            date_since: &self.since,
            // The resolved end always travels: the form's end date is
            // optional, the tracker's field is not.
            date_until: self.resolved_until(),
            absence_type: self.absence_type,
            users_id: user_id,
            half_day: self.half_day.then_some(true),
            count_hours: self.count_hours,
            sick_note: self.sick_note.then_some(true),
            note: self.note.as_deref(),
            public_note: self.public_note.as_deref(),
        }
    }
}

/// `POST /v4/absences`'s body: only the fields that apply are sent.
#[derive(Serialize)]
struct AbsenceWire<'a> {
    date_since: &'a str,
    date_until: &'a str,
    #[serde(rename = "type")]
    absence_type: i64,
    users_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    half_day: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    count_hours: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sick_note: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    public_note: Option<&'a str>,
}

#[derive(Deserialize)]
struct AbsenceReply {
    data: RawAbsence,
}

#[derive(Deserialize)]
struct AbsencesReply {
    data: Vec<RawAbsence>,
}

/// One `UsersNonbusinessDayV2`: a user and the days that apply to them.
#[derive(Deserialize)]
struct RawUsersNonbusinessDays {
    users_id: i64,
    days: Vec<RawNonbusinessDay>,
}

/// One `NonbusinessDayV2`: only the fields the lane reads.
#[derive(Deserialize)]
struct RawNonbusinessDay {
    id: i64,
    name: String,
    half_day: bool,
    evaluated_date: String,
}

#[derive(Deserialize)]
struct TargetHoursReply {
    targethours: Vec<RawTargetHours>,
}

/// One `TargetHourV1`: only the fields the week's target needs.
#[derive(Deserialize)]
struct RawTargetHours {
    id: i64,
    users_id: i64,
    date_since: String,
    #[serde(default)]
    date_until: Option<String>,
    #[serde(flatten)]
    schedule: RawTargetSchedule,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum RawTargetSchedule {
    Weekly {
        monday: f64,
        tuesday: f64,
        wednesday: f64,
        thursday: f64,
        friday: f64,
        saturday: f64,
        sunday: f64,
    },
    Monthly {
        monthly_target: f64,
        workday_monday: bool,
        workday_tuesday: bool,
        workday_wednesday: bool,
        workday_thursday: bool,
        workday_friday: bool,
        workday_saturday: bool,
        workday_sunday: bool,
    },
}

impl RawTargetHours {
    fn stored(self) -> StoredTargetHours {
        StoredTargetHours {
            id: self.id,
            user_id: self.users_id,
            since: self.date_since,
            until: self.date_until,
            schedule: match self.schedule {
                RawTargetSchedule::Weekly {
                    monday,
                    tuesday,
                    wednesday,
                    thursday,
                    friday,
                    saturday,
                    sunday,
                } => TargetSchedule::Weekly {
                    hours: [
                        monday, tuesday, wednesday, thursday, friday, saturday, sunday,
                    ],
                },
                RawTargetSchedule::Monthly {
                    monthly_target,
                    workday_monday,
                    workday_tuesday,
                    workday_wednesday,
                    workday_thursday,
                    workday_friday,
                    workday_saturday,
                    workday_sunday,
                } => TargetSchedule::Monthly {
                    target: monthly_target,
                    workdays: [
                        workday_monday,
                        workday_tuesday,
                        workday_wednesday,
                        workday_thursday,
                        workday_friday,
                        workday_saturday,
                        workday_sunday,
                    ],
                },
            },
        }
    }
}

/// One `AbsenceV4`, day- or hour-based: only the fields the lane reads.
#[derive(Deserialize)]
struct RawAbsence {
    id: i64,
    users_id: i64,
    date_since: String,
    #[serde(default)]
    date_until: Option<String>,
    #[serde(rename = "type", default)]
    absence_type: Option<i64>,
    status: i64,
    #[serde(default, alias = "half_day")]
    is_half_day: bool,
    #[serde(default)]
    count_hours: Option<f64>,
    #[serde(default)]
    sick_note: Option<bool>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    public_note: Option<String>,
    #[serde(default)]
    count_days: Option<f64>,
}

impl RawAbsence {
    /// The stored Absence, or `None` when Clockodo masks its type (it
    /// does that for other users' Absences; tca asks for its own only).
    fn absence(self) -> Option<StoredAbsence> {
        Some(StoredAbsence {
            id: self.id,
            since: self.date_since.clone(),
            until: self.date_until.unwrap_or(self.date_since),
            absence_type: self.absence_type?,
            status: self.status,
            half_day: self.is_half_day,
            count_hours: self.count_hours,
            sick_note: self.sick_note,
            note: self.note.filter(|note| !note.trim().is_empty()),
            public_note: self.public_note.filter(|note| !note.trim().is_empty()),
            count_days: self.count_days,
        })
    }
}

/// `billable` of an entry that is on a bill.
const BILLED: i64 = 2;

/// A Time entry as Clockodo has it now.
pub(crate) enum Live {
    There {
        entry: StoredTimeEntry,
        billed: bool,
    },
    /// It exists, but far from where it was or as something else.
    Elsewhere {
        billed: bool,
        since: Option<i64>,
        /// `None` if it is no span of work any more. Its names may be missing.
        entry: Option<StoredTimeEntry>,
    },
    Gone,
}

/// The span to look for `entry` in.
fn around(entry: &StoredTimeEntry) -> Result<(Timestamp, Timestamp), TrackerError> {
    let timestamp = |seconds| {
        Timestamp::from_second(seconds).map_err(|err| TrackerError::Server(err.to_string()))
    };
    let (since, until) = (timestamp(entry.since)?, timestamp(entry.until)?);
    Ok((
        since.saturating_sub(WIDEN).unwrap_or(since),
        until.saturating_add(WIDEN).unwrap_or(until),
    ))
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
    /// When it starts, whatever its type.
    fn started(&self) -> Option<i64> {
        let since = self.time_since.parse::<Timestamp>().ok()?;
        Some(since.as_second())
    }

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

/// What a Clockodo read did, shared by [`TimeTracker::refresh`] and
/// [`TimeTracker::refresh_edit_lock`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    /// No tracker, or one that needs login: Clockodo wasn't asked.
    Skipped,
    /// Clockodo answered with what is already stored.
    Unchanged,
    /// Something stored changed: the caller announces it.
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
    /// Also held for a whole booking or deletion: a refresh read before a
    /// booking can't write over it (dropping its entry).
    /// Only taken through [`Connection::exclusively`].
    refreshing: Mutex<()>,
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

/// The login a Clockodo read or write started under: an answer may only be
/// used while this is still the connected login, and writes run exclusively.
pub(crate) struct Connection<'a> {
    tracker: &'a TimeTracker,
    generation: u64,
    user_id: i64,
}

impl Connection<'_> {
    /// Whether the login that asked is still the connected one. The caller
    /// holds the store lock, so the answer cannot change before it acts.
    /// Both the generation and the user id must match: until a test proves
    /// every replacement bumps the generation, either alone could miss one.
    pub(crate) fn is_current(&self, store: &Store) -> Result<bool, TrackerError> {
        Ok(
            *lock(&self.tracker.connection_generation) == self.generation
                && self.is_same_login(store)?,
        )
    }

    /// Whether the connected login is still the user this token was taken
    /// for, whatever its generation.
    pub(crate) fn is_same_login(&self, store: &Store) -> Result<bool, TrackerError> {
        Ok(store.time_tracker()?.map(|now| now.user_id) == Some(self.user_id))
    }

    /// Runs `work` holding the tracker's one-at-a-time lock: a refresh,
    /// booking or deletion never interleaves with another.
    pub(crate) fn exclusively<T>(&self, work: impl FnOnce() -> T) -> T {
        let _one_at_a_time = lock(&self.tracker.refreshing);
        work()
    }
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
    /// Everything read is written in one transaction, so a failed write
    /// leaves the cache as it was: the caller never has to announce a
    /// change that was only half committed.
    pub fn refresh(
        &self,
        store: &Mutex<Store>,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Refresh, TrackerError> {
        let Some(connection) = self.connection(&lock(store))? else {
            return Ok(Refresh::Skipped);
        };
        connection.exclusively(|| self.refresh_locked(store, from, to, &connection))
    }

    /// [`Self::refresh`], holding the tracker's exclusive lock.
    fn refresh_locked(
        &self,
        store: &Mutex<Store>,
        from: Timestamp,
        to: Timestamp,
        connection: &Connection<'_>,
    ) -> Result<Refresh, TrackerError> {
        let tracker = {
            let store = lock(store);
            if !connection.is_current(&store)? {
                return Ok(Refresh::Skipped);
            }
            let Some(tracker) = store.time_tracker()? else {
                return Ok(Refresh::Skipped);
            };
            tracker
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
                return Ok(if self.refused(store, &tracker, &api_key, connection)? {
                    Refresh::LoggedOut
                } else {
                    Refresh::Skipped
                });
            }
            other => other?,
        };
        // Customer colors are best-effort: an unavailable customer endpoint
        // must not discard a successful Time-entry refresh or its last colors.
        let customers = best_effort("customer_colors", self.api.customer_colors(login));
        // Absences are best-effort too (#128): an unavailable absences
        // endpoint keeps the last fetched ones. Clockodo filters them
        // by the year they start in, so ask for the widened window's
        // years and the one before: an Absence starting last year can
        // still run into this one.
        let years = absence_years(since, until);
        let mut absence_login_refused = false;
        let absences = match self.api.absences(login, tracker.user_id, &years) {
            Ok(absences) => Some(absences),
            // The same refusal a Time-entry read gets: a warm picker cache
            // must not hide that the key is refused.
            Err(TrackerError::WrongLogin) => {
                absence_login_refused = self.refused(store, &tracker, &api_key, connection)?;
                None
            }
            Err(err) => {
                Record::new(Level::Warn, Category::Tracking, Operation::new("absences"))
                    .with_error(&err)
                    .emit();
                None
            }
        };
        // Nonbusiness days are best-effort as well (#600): any failure keeps
        // the last ones. A refused key is the entries read's to notice.
        let nonbusiness_years: Vec<i64> = (utc_year(since)..=utc_year(until)).collect();
        let nonbusiness_days = best_effort(
            "nonbusiness_days",
            self.api
                .nonbusiness_days(login, tracker.user_id, &nonbusiness_years),
        );
        // So are Target hours (#601).
        let target_hours = best_effort(
            "target_hours",
            self.api.target_hours(login, tracker.user_id),
        );
        let mut store = lock(store);
        // Connected anew while Clockodo answered: that answer is someone
        // else's, or older than the new connection.
        if !connection.is_current(&store)? {
            return Ok(Refresh::Skipped);
        }
        let changed = store.replace_time_tracker_cache(
            since.as_second()..until.as_second(),
            &entries,
            customers.as_deref(),
            absences.as_deref().map(|found| (&years[..], found)),
            nonbusiness_days
                .as_deref()
                .map(|found| (&nonbusiness_years[..], found)),
            target_hours.as_deref(),
        )?;
        // The Absence read was refused: the good Time-entry answer above is
        // kept, but the tracker needs login, as after a refused entry read.
        if absence_login_refused {
            return Ok(Refresh::LoggedOut);
        }
        Ok(if changed {
            Refresh::Changed
        } else {
            Refresh::Unchanged
        })
    }

    /// Reconciles the connected tracker's edit lock with Clockodo on
    /// startup (#333): reads `GET /v4/users/me` once and updates the stored
    /// fixed and rolling locks when Clockodo reports another value. A field
    /// the answer omits keeps its stored value. No tracker, or one that
    /// needs login, is skipped without a request; a refused key marks it
    /// needs login, as during a refresh. The connection generation is
    /// checked before writing, so a reconnect during the read wins and the
    /// old answer is discarded.
    pub fn refresh_edit_lock(&self, store: &Mutex<Store>) -> Result<Refresh, TrackerError> {
        let Some(connection) = self.connection(&lock(store))? else {
            return Ok(Refresh::Skipped);
        };
        let tracker = {
            let store = lock(store);
            if !connection.is_current(&store)? {
                return Ok(Refresh::Skipped);
            }
            let Some(tracker) = store.time_tracker()? else {
                return Ok(Refresh::Skipped);
            };
            tracker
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
        let me = match self.api.me(login) {
            Err(TrackerError::WrongLogin) => {
                return Ok(if self.refused(store, &tracker, &api_key, &connection)? {
                    Refresh::LoggedOut
                } else {
                    Refresh::Skipped
                });
            }
            other => other?,
        };
        let store = lock(store);
        // Connected anew while Clockodo answered: that answer belongs to
        // the earlier connection and must not rewrite the new lock.
        if !connection.is_current(&store)? || store.time_tracker()?.as_ref() != Some(&tracker) {
            return Ok(Refresh::Skipped);
        }
        let changed =
            store.reconcile_time_tracker_edit_lock(me.edit_lock.as_deref(), me.edit_lock_dyn)?;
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
        connection: &Connection<'_>,
    ) -> Result<bool, TrackerError> {
        let store = lock(store);
        if !connection.is_current(&store)? {
            return Ok(false);
        }
        if store.time_tracker()?.as_ref() == Some(tracker)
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
        call: impl FnOnce(Login<'_>, &StoredTimeTracker, &Connection<'_>) -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        let (tracker, connection) = {
            let store = lock(store);
            let tracker = store
                .time_tracker()?
                .filter(|tracker| !tracker.needs_login)
                .ok_or(TrackerError::NeedsLogin)?;
            let connection = self.connection(&store)?.ok_or(TrackerError::NeedsLogin)?;
            (tracker, connection)
        };
        let api_key = self
            .api_key(&tracker.email)?
            .ok_or(TrackerError::NeedsLogin)?;
        let login = Login {
            email: &tracker.email,
            api_key: &api_key,
        };
        match call(login, &tracker, &connection) {
            Err(TrackerError::WrongLogin) => {
                self.refused(store, &tracker, &api_key, &connection)?;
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
            let started = self.connection(&lock(store))?;
            match self.fetch_pickers(store) {
                Ok((connection, fetched)) => {
                    if self.seed_picker_cache(store, &connection, &fetched) {
                        return Ok(fetched);
                    }
                }
                // The previous login's key was refused while the login was
                // replaced (#214 review): that is not the new connection's
                // refusal, so ask again for the login that replaced it.
                Err(TrackerError::NeedsLogin) => {
                    let replaced = match &started {
                        Some(started) => !started.is_current(&lock(store))?,
                        // Nothing was connected at the start: retry only if
                        // a login arrived meanwhile.
                        None => lock(store).time_tracker()?.is_some(),
                    };
                    if !replaced {
                        return Err(TrackerError::NeedsLogin);
                    }
                }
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
        let (connection, fetched) = self.fetch_pickers(store)?;
        self.seed_picker_cache(store, &connection, &fetched);
        Ok(fetched)
    }

    /// Caches `fetched` for the connection it was fetched under unless that
    /// connection changed since, saying whether it cached. The store is
    /// read first and held across the connection check and the write,
    /// in `connect`/`disconnect`'s lock order: they replace the stored
    /// tracker before bumping the generation, so a fetch for the
    /// previous login can't seed after the new one is stored, and an
    /// invalidation racing the fetch either lands first (and this
    /// refuses) or waits and then clears what was seeded.
    fn seed_picker_cache(
        &self,
        store: &Mutex<Store>,
        connection: &Connection<'_>,
        fetched: &Pickers,
    ) -> bool {
        let store = lock(store);
        if !store
            .time_tracker()
            .is_ok_and(|now| now.is_some_and(|tracker| !tracker.needs_login))
        {
            return false;
        }
        if !connection.is_current(&store).is_ok_and(|current| current) {
            return false;
        }
        *lock(&self.picker_cache) = Some((connection.user_id, fetched.clone()));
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

    /// One picker-list fetch under the connected login, with the connection
    /// it started under. The caller holds [`Self::picker_fetch`].
    fn fetch_pickers(
        &self,
        store: &Mutex<Store>,
    ) -> Result<(Connection<'_>, Pickers), TrackerError> {
        let connection = self
            .connection(&lock(store))?
            .ok_or(TrackerError::NeedsLogin)?;
        let fetched = self.with_login(store, |login, _, _| self.api.pickers(login))?;
        Ok((connection, fetched))
    }

    /// The connected login as a token, if one is connected. The caller
    /// holds the store lock, so the token matches what it read.
    pub(crate) fn connection(&self, store: &Store) -> Result<Option<Connection<'_>>, TrackerError> {
        let Some(tracker) = store.time_tracker()? else {
            return Ok(None);
        };
        Ok(Some(Connection {
            tracker: self,
            generation: *lock(&self.connection_generation),
            user_id: tracker.user_id,
        }))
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
        self.create_unless_landed(store, entry, &mut None)
    }

    /// [`TimeTracker::create`], for a booking that may be tried again after
    /// an answer was lost. `known` is what Clockodo listed before the first
    /// POST: an entry like this one that is not among them is that booking,
    /// and nothing is sent.
    pub(crate) fn create_unless_landed(
        &self,
        store: &Mutex<Store>,
        entry: &NewEntry<'_>,
        known: &mut Option<Vec<i64>>,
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
        self.with_login(store, |login, tracker, _| {
            self.create_as(login, tracker, entry, (since, until), (from, to), known)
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
        known: &mut Option<Vec<i64>>,
    ) -> Result<Created, TrackerError> {
        let landed = |found: Vec<StoredTimeEntry>, known: &[i64]| {
            found
                .into_iter()
                .find(|made| {
                    !known.contains(&made.id)
                        && made.since == since.as_second()
                        && made.until == until.as_second()
                        && made.text.as_deref() == entry.text
                        && made.customer_id == Some(entry.customers_id)
                        && made.project_id == entry.projects_id
                        && made.subproject_id == entry.subprojects_id
                        && made.service_id == Some(entry.services_id)
                })
                .map(|made| Created {
                    id: made.id,
                    billable: made.billable,
                })
        };
        // What is there before the POST, from Clockodo itself: the
        // cache may not cover this span.
        let there = self.api.entries(login, tracker.user_id, from, to)?;
        let known: &[i64] = match known {
            Some(known) => {
                if let Some(made) = landed(there, known) {
                    return Ok(made);
                }
                known
            }
            None => known.insert(there.into_iter().map(|before| before.id).collect()),
        };
        let lost = match self.api.create(login, entry) {
            Err(TrackerError::Unreachable(what) | TrackerError::Server(what)) => what,
            other => return other,
        };
        let found = self
            .api
            .entries(login, tracker.user_id, from, to)
            .map_err(|_| TrackerError::Uncertain(lost.clone()))?;
        landed(found, known).ok_or(TrackerError::Unreachable(lost))
    }

    /// What became of an entry last seen as `before`.
    pub(crate) fn live(
        &self,
        store: &Mutex<Store>,
        before: &StoredTimeEntry,
    ) -> Result<Live, TrackerError> {
        self.with_login(store, |login, tracker, _| {
            self.api.live(login, tracker.user_id, before)
        })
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
        self.with_login(store, |login, tracker, connection| {
            match self.api.entry(login, tracker.user_id, before) {
                Ok(Some(live)) if live != *before => {
                    reconcile_if_same_user(store, connection, id, Some(&live))?;
                    return Err(TrackerError::Stale(
                        "this Time entry changed in Clockodo since it was loaded; refresh and try again"
                            .into(),
                    ))
                }
                Ok(None) => {
                    reconcile_if_same_user(store, connection, id, None)?;
                    return Err(TrackerError::Stale(
                        "this Time entry changed in Clockodo since it was loaded; refresh and try again"
                            .into(),
                    ))
                }
                Ok(Some(_)) => {}
                Err(TrackerError::NotFound(message)) => {
                    reconcile_if_same_user(store, connection, id, None)?;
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
        self.with_login(store, |login, tracker, connection| {
            let entries = self.api.entries(login, tracker.user_id, from, to)?;
            let mut store = lock(store);
            // Reconnected while Clockodo answered: the entries are the
            // previous login's and must not reach this cache.
            if !connection.is_current(&store)? {
                return Err(TrackerError::Refused(
                    "Clockodo was reconnected while reading entries; try again".into(),
                ));
            }
            store.replace_time_entries(from.as_second()..to.as_second(), &entries)?;
            Ok(())
        })
    }
    /// Whether entry `id` still exists in Clockodo, fetched by id
    /// under the login that sent the DELETE (#126 review): a span
    /// listing could miss an entry another client moved.
    pub fn entry_exists(&self, store: &Mutex<Store>, id: i64) -> Result<bool, TrackerError> {
        self.with_login(store, |login, _, _| self.api.entry_exists(login, id))
    }

    /// Deletes the Time entry `id` in Clockodo, answering with the user
    /// whose login sent the DELETE (the reconnect check's baseline) —
    /// or, when the answer was lost, that same user with `deleted` as
    /// [`TrackerError::Uncertain`](TrackerError::Uncertain)'s payload
    /// already reconciled: the entry is gone, verified by id under the
    /// DELETE's own login (#126 review).
    pub fn delete(&self, store: &Mutex<Store>, id: i64) -> Result<(bool, i64), TrackerError> {
        self.with_login(store, |login, tracker, _| {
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

    /// Books one Absence for the connected login (#128). The POST
    /// isn't idempotent, so an unanswered one is never sent again: the
    /// user's Absences are read before it and again after a lost
    /// answer, and an unknown one matching what was sent is the
    /// booking. A collision names the Absences it hit, by their dates
    /// where tca already holds them. Answers with the Absence as
    /// Clockodo stored it — status included — and the user it booked
    /// as.
    pub fn create_absence(
        &self,
        store: &Mutex<Store>,
        absence: &NewAbsence,
        for_user: Option<i64>,
    ) -> Result<(StoredAbsence, i64), TrackerError> {
        self.with_login(store, |login, tracker, connection| {
            // The login the booking started under: if a reconnect replaced
            // it before this resolution, send nothing, so Clockodo never
            // stores the Absence under the replacement login.
            if for_user != Some(tracker.user_id) {
                return Err(TrackerError::Refused(
                    "Clockodo was reconnected while booking; nothing was sent, try again".into(),
                ));
            }
            // Both dates are validated here too: a direct Rust caller can
            // send a malformed one, and it must never reach Clockodo.
            let date = |text: &str, field: &str| -> Result<jiff::civil::Date, TrackerError> {
                text.parse().map_err(|_| {
                    TrackerError::Refused(format!("{field} {text:?} is not a valid date"))
                })
            };
            let since = date(&absence.since, "start date")?;
            let until = date(absence.resolved_until(), "end date")?;
            let years: Vec<i64> = [i64::from(since.year()), i64::from(until.year())]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let known = self.api.absences(login, tracker.user_id, &years)?;
            let known_ids: Vec<i64> = known.iter().map(|one| one.id).collect();
            // Reconnected since this login was resolved: send nothing
            // under the replacement login (its answer would be someone
            // else's booking). The window after this check is the same
            // unavoidable one Time-entry booking accepts, covered below
            // by the post-hoc check.
            if !connection.is_current(&lock(store))? {
                return Err(TrackerError::Refused(
                    "Clockodo was reconnected while booking; nothing was sent, try again".into(),
                ));
            }
            let made = match self.api.create_absence(login, tracker.user_id, absence) {
                Ok(made) => made,
                Err(TrackerError::AbsenceRefused { message, colliding }) => {
                    let dates: Vec<String> = colliding
                        .iter()
                        .filter_map(|id| known.iter().find(|one| one.id == *id))
                        .map(|one| {
                            if one.since == one.until {
                                one.since.clone()
                            } else {
                                format!("{} to {}", one.since, one.until)
                            }
                        })
                        .collect();
                    let message = if dates.is_empty() {
                        message
                    } else {
                        format!("{message}: {}", dates.join(", "))
                    };
                    return Err(TrackerError::AbsenceRefused { message, colliding });
                }
                Err(TrackerError::Unreachable(what) | TrackerError::Server(what)) => {
                    let found = self
                        .api
                        .absences(login, tracker.user_id, &years)
                        .map_err(|_| TrackerError::Uncertain(what.clone()))?;
                    match found
                        .into_iter()
                        .find(|one| !known_ids.contains(&one.id) && absence.matches(one))
                    {
                        Some(made) => made,
                        // No match does not prove the POST failed (the
                        // answer was lost, the listing may lag): never
                        // invite a second POST.
                        None => return Err(TrackerError::Uncertain(what)),
                    }
                }
                Err(err) => return Err(err),
            };
            Ok((made, tracker.user_id))
        })
    }

    /// Reads the user's Absences starting in `years` fresh from Clockodo
    /// and reseeds the cache with them (#268): the pre-booking guard never
    /// trusts the week on screen. A login replaced while Clockodo answered
    /// refuses instead of caching or acting on the previous one's Absences.
    pub fn fresh_absences(
        &self,
        store: &Mutex<Store>,
        years: &[i64],
    ) -> Result<Vec<StoredAbsence>, TrackerError> {
        let connection = self.connection(&lock(store))?;
        let absences = self.with_login(store, |login, tracker, _| {
            self.api.absences(login, tracker.user_id, years)
        })?;
        let mut store = lock(store);
        // Reconnected or disconnected while Clockodo answered: that answer
        // belongs to the earlier login and must not be acted on.
        let current = match connection {
            Some(connection) => connection.is_current(&store)?,
            None => false,
        };
        if !current {
            return Err(TrackerError::Refused(
                "Clockodo was reconnected while Absences were read; try again".into(),
            ));
        }
        store.replace_absences(years, &absences)?;
        Ok(absences)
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

fn reconcile_if_same_user(
    store: &Mutex<Store>,
    connection: &Connection<'_>,
    entry_id: i64,
    live: Option<&StoredTimeEntry>,
) -> Result<(), TrackerError> {
    let mut store = lock(store);
    if connection.is_current(&store)? {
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

// Clockodo failures reach a record as a closed kind and status, never
// their text (which names entries, customers and URLs).
impl Sanitized for TrackerError {
    fn kind(&self) -> &'static str {
        match self {
            Self::NoKeyring => "no_keyring",
            Self::InvalidEmail => "invalid_email",
            Self::WrongLogin => "wrong_login",
            Self::RateLimited => "rate_limited",
            Self::NeedsLogin => "needs_login",
            Self::Refused(_) => "refused",
            Self::AbsenceRefused { .. } => "absence_refused",
            Self::NotFound(_) => "not_found",
            Self::Stale(_) => "stale",
            Self::Unreachable(_) => "unreachable",
            Self::Uncertain(_) => "uncertain",
            Self::Server(_) => "server",
            Self::Keyring(_) => "keyring",
            Self::Store(_) => "store",
        }
    }

    fn status(&self) -> Option<u16> {
        match self {
            Self::WrongLogin => Some(401),
            Self::RateLimited => Some(429),
            Self::NotFound(_) => Some(404),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn connection(tracker: &TimeTracker) -> Connection<'_> {
        Connection {
            tracker,
            generation: 0,
            user_id: 42,
        }
    }

    #[test]
    fn a_tracker_error_records_only_its_kind_and_status() {
        let canary = "CANARY Clockodo Customer";
        let line = |error: &TrackerError| {
            Record::new(Level::Trace, Category::Tracking, Operation::TRACKING)
                .with_error(error)
                .to_string()
        };
        let refused = line(&TrackerError::Refused(canary.into()));
        assert!(refused.contains("kind=refused"));
        assert!(!refused.contains(canary));
        let store = line(&TrackerError::Store(StoreError::NotALocalRow(
            canary.into(),
        )));
        assert!(store.contains("kind=store"));
        assert!(!store.contains(canary));
        assert!(line(&TrackerError::RateLimited).contains("status=429"));
        // Also raised locally, before any request.
        assert!(!line(&TrackerError::NeedsLogin).contains("status="));
    }

    #[test]
    fn exclusively_holds_the_one_at_a_time_lock_for_the_whole_work() {
        let tracker = TimeTracker::new(None, Url::parse("https://example.org/").unwrap(), "app");
        let connection = connection(&tracker);
        assert!(tracker.refreshing.try_lock().is_ok(), "free before");
        let held = connection.exclusively(|| tracker.refreshing.try_lock().is_err());
        assert!(held, "held for the whole closure");
        assert!(tracker.refreshing.try_lock().is_ok(), "released after");
    }

    #[test]
    fn exclusively_serializes_concurrent_work() {
        let tracker = TimeTracker::new(None, Url::parse("https://example.org/").unwrap(), "app");
        let connection = connection(&tracker);
        let inside = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..50 {
                        connection.exclusively(|| {
                            let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                            most.fetch_max(now, Ordering::SeqCst);
                            // Widen the window a broken lock would show in.
                            std::thread::yield_now();
                            inside.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                });
            }
        });
        assert_eq!(most.load(Ordering::SeqCst), 1, "never two at once");
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    fn raw_entry(since: &str, until: Option<&str>, duration: Option<i64>) -> RawEntry {
        RawEntry {
            id: 1,
            time_since: since.into(),
            time_until: until.map(str::to_owned),
            duration,
            customers_name: Some("Acme".into()),
            projects_name: None,
            services_name: Some("Dev".into()),
            text: None,
            billable: Some(1),
            customers_id: Some(1),
            projects_id: None,
            subprojects_id: None,
            services_id: Some(5),
        }
    }

    #[test]
    fn raw_entries_skip_lump_sums_running_clocks_and_bad_times() {
        assert!(
            raw_entry("2026-12-14T08:00:00Z", Some("2026-12-14T09:00:00Z"), None)
                .time_entry()
                .unwrap()
                .is_none()
        );
        assert!(
            raw_entry("2026-12-14T08:00:00Z", None, Some(60))
                .time_entry()
                .unwrap()
                .is_none()
        );
        let bad = raw_entry("not a time", Some("2026-12-14T09:00:00Z"), Some(60))
            .time_entry()
            .unwrap_err();
        assert!(bad.to_string().contains("not a time"), "{bad}");
        let good = raw_entry(
            "2026-12-14T08:00:00Z",
            Some("2026-12-14T09:00:00Z"),
            Some(60),
        )
        .time_entry()
        .unwrap()
        .unwrap();
        assert_eq!(good.customer, "Acme");
        assert_eq!(good.service, "Dev");
        assert!(good.billable);
    }

    #[test]
    fn tracker_error_display_covers_keyring_and_store() {
        let keyring = TrackerError::Keyring("locked".into());
        assert!(keyring.to_string().contains("locked"));
        let store = TrackerError::Store(crate::store::StoreError::NotALocalRow("row".into()));
        assert!(store.to_string().contains("row"));
        assert_eq!(keyring.kind(), "keyring");
        assert_eq!(store.kind(), "store");
    }

    #[test]
    fn absence_field_names_cover_every_documented_field() {
        for (field, expected) in [
            ("date_since", "start date"),
            ("date_until", "end date"),
            ("half_day", "half day"),
            ("count_hours", "hours"),
            ("sick_note", "sick note"),
            ("note", "note"),
            ("public_note", "public note"),
            ("type", "type"),
            ("custom_field", "custom field"),
        ] {
            assert_eq!(absence_field(field), expected);
        }
    }

    #[test]
    fn refusal_fields_read_arrays_wrapped_lists_objects_and_scalars() {
        assert_eq!(refusal_fields(None), Vec::<String>::new());
        assert_eq!(
            refusal_fields(Some(&serde_json::json!(["a", "b"]))),
            ["a", "b"]
        );
        assert_eq!(
            refusal_fields(Some(&serde_json::json!({"fields": ["note"]}))),
            ["note"]
        );
        let keys = refusal_fields(Some(&serde_json::json!({"a": 1, "b": 2})));
        assert_eq!(keys, ["a", "b"]);
        assert_eq!(
            refusal_fields(Some(&serde_json::json!(5))),
            Vec::<String>::new()
        );
    }

    #[test]
    fn absence_type_labels_cover_all_types_and_the_fallback() {
        for kind in 1..=15 {
            assert!(!absence_type_label(kind).is_empty());
        }
        assert_eq!(absence_type_label(3), "Reduction of overtime");
        assert_eq!(absence_type_label(8), "Home office");
        assert_eq!(absence_type_label(9), "Work out of office");
        assert_eq!(absence_type_label(99), "Absence");
    }

    #[test]
    fn picker_flags_and_subprojects_read_their_raw_shapes() {
        for (written, expected) in [("1", true), ("0", false), ("null", false), ("true", true)] {
            let raw: RawPickCustomer = serde_json::from_str(&format!(
                r#"{{"id":1,"name":"Acme","billable_default":{written}}}"#
            ))
            .unwrap();
            assert_eq!(raw.billable_default, expected, "{written}");
        }
        let raw: RawPickProject = serde_json::from_str(
            r#"{"id":10,"customers_id":1,"name":"Web","billable_default":1,"service_assignments":[5]}"#,
        )
        .unwrap();
        assert_eq!(raw.customer_id, 1);
        assert_eq!(raw.service_assignments, [5]);

        let subproject = PickSubproject::from(RawPickSubproject {
            id: 20,
            project_id: 10,
            name: "Sub".into(),
            billable_default: true,
            service_assignments: vec![5],
        });
        assert_eq!(subproject.project_id, 10);
        assert_eq!(subproject.name, "Sub");
    }

    #[test]
    fn absence_refusals_cover_the_documented_delete_rule_and_keyring_errors() {
        let refused = absence_refusal(
            r#"{"errors":[{"error":{"type":"AbsenceHasToBeDeclined","message":"no"}}]}"#,
            reqwest::StatusCode::UNPROCESSABLE_ENTITY,
        );
        assert!(refused.to_string().contains("declined"), "{refused}");
        assert!(matches!(
            TrackerError::from(keyring_core::Error::NoStorageAccess("x".into())),
            TrackerError::NoKeyring
        ));
        assert!(matches!(
            TrackerError::from(keyring_core::Error::NoEntry),
            TrackerError::Keyring(_)
        ));
        let _ = TimeTracker::with_default_keyring("com.example.test");
    }
}
