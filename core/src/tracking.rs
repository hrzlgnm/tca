// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Booking Time entries (decisions #17, #18, #26, #27), and the
//! Tracking mappings kept per Category. Unlike Calendar edits these are awaited remote calls, not
//! Pending changes, because Clockodo's POST is not idempotent (ADR 0007).
//! Tracking mappings live in the local store only, and nothing links a Time
//! entry to an Occurrence (ADR 0019).

use std::sync::Mutex;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{
    api::{ApiError, ErrorKind},
    history::{ActionKind, Refusal},
    logging::{self, Category, Field, Level, Operation},
    mutex::lock,
    store::Store,
};

pub mod clockodo;
pub mod store;
mod targets;
pub mod undo;
pub mod views;

use clockodo::{
    ABSENCE_TYPES, Connection, Live, NewAbsence, NewEntry, Pickers, TimeTracker, TrackerError,
    absence_blocks_work, absence_type_label, allows_sick_note, is_hour_based,
};
use store::{StoredAbsence, StoredCustomerBookingPreference, StoredMapping, StoredTimeEntry};
use views::{AbsenceView, TimeEntrySnapshot, TimeEntryView};

/// What to book on: the ids a Tracking mapping stores.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub customer_id: i64,
    pub project_id: Option<i64>,
    pub subproject_id: Option<i64>,
    pub service_id: i64,
    /// Asked for; Clockodo may decide otherwise.
    pub billable: bool,
}

/// One booking from the tracking dialog: a Time entry, with the Category
/// whose Tracking mapping it keeps, if any.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Booking {
    /// The Category the choice is kept under as a Tracking mapping
    /// (ADR 0020); none keeps no mapping.
    pub category: Option<String>,
    pub choice: Choice,
    /// RFC 3339 instants.
    pub start: String,
    pub end: String,
    /// The entry's description.
    pub text: String,
    /// The Display zone (`tzdata` name): day boundaries for the edit lock
    /// and the Absence guard are the user's days, not UTC's (#126 review).
    #[serde(default = "utc_zone")]
    pub zone: String,
    /// The entries this one covers, to delete once it is saved (#616).
    #[serde(default)]
    pub covered: Vec<i64>,
}

fn utc_zone() -> String {
    "UTC".to_owned()
}

/// One edit to a booked Time entry (#126): the entry's id and its new
/// fields. Carries no Category — an edit never writes a Tracking
/// mapping or the last-used choice.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryEdit {
    pub entry_id: i64,
    /// The exact entry snapshot the user opened.
    pub expected: TimeEntrySnapshot,
    pub choice: Choice,
    /// RFC 3339 instants on one day.
    pub start: String,
    pub end: String,
    pub text: String,
    /// The Display zone: day boundaries are the user's days (#126 review).
    #[serde(default = "utc_zone")]
    pub zone: String,
    /// The entries this one covers, to delete once it is saved (#616).
    #[serde(default)]
    pub covered: Vec<i64>,
}

/// [`book`]'s answer: the Time entry as Clockodo stored it.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Booked {
    pub entry: TimeEntryView,
    /// What became of the covered entries, if there were any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered: Option<Covered>,
    /// The action Undo would reverse, if this made one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undo: Option<u32>,
}

/// How deleting the covered entries went: one at a time, stopping at the
/// first that fails. The saved entry stands either way.
#[derive(specta::Type, Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Covered {
    pub deleted: Vec<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<CoveredFailure>,
}

#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoveredFailure {
    pub entry_id: i64,
    pub message: String,
}

/// A stored Tracking mapping, with its names as of the booking that
/// stored it.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub choice: Choice,
    pub customer: String,
    pub project: Option<String>,
    pub subproject: Option<String>,
    pub service: String,
}

/// Locally configured customer defaults and booking visibility.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomerBookingPreference {
    pub customer_id: i64,
    pub customer: String,
    pub project_default_set: bool,
    pub project_id: Option<i64>,
    pub project: Option<String>,
    pub service_id: Option<i64>,
    pub service: Option<String>,
    pub hidden_from_picker: bool,
}

impl From<StoredCustomerBookingPreference> for CustomerBookingPreference {
    fn from(preference: StoredCustomerBookingPreference) -> Self {
        Self {
            customer_id: preference.customer_id,
            customer: preference.customer,
            project_default_set: preference.project_default_set,
            project_id: preference.project_id,
            project: preference.project,
            service_id: preference.service_id,
            service: preference.service,
            hidden_from_picker: preference.hidden_from_picker,
        }
    }
}

impl From<TrackerError> for ApiError {
    fn from(err: TrackerError) -> Self {
        let kind = match err {
            TrackerError::NeedsLogin | TrackerError::WrongLogin | TrackerError::NoKeyring => {
                ErrorKind::NeedsLogin
            }
            TrackerError::Refused(_)
            | TrackerError::AbsenceRefused { .. }
            | TrackerError::NotFound(_)
            | TrackerError::Stale(_)
            | TrackerError::InvalidEmail => ErrorKind::Validation,
            TrackerError::Uncertain(_) => ErrorKind::BookingUncertain,
            TrackerError::RateLimited | TrackerError::Unreachable(_) | TrackerError::Server(_) => {
                ErrorKind::Network
            }
            TrackerError::Keyring(_) | TrackerError::Store(_) => ErrorKind::Internal,
        };
        ApiError::new(kind, err.to_string())
    }
}

/// The picker lists for display and preselection: from the tracker's
/// cache when it holds lists for the connected user (#127).
pub fn pickers(tracker: &TimeTracker, store: &Mutex<Store>) -> Result<Pickers, ApiError> {
    logging::outcome(
        Category::Tracking,
        Operation::new("pickers"),
        Level::Debug,
        || Ok(tracker.pickers(store)?),
        |pickers| {
            vec![
                Field::Count("customers", pickers.customers.len() as u64),
                Field::Count("projects", pickers.projects.len() as u64),
                Field::Count("services", pickers.services.len() as u64),
            ]
        },
    )
}

/// The picker lists available to new bookings, excluding Customers hidden
/// from the picker locally. Settings use [`pickers`] so those Customers
/// remain manageable.
pub fn booking_pickers(tracker: &TimeTracker, store: &Mutex<Store>) -> Result<Pickers, ApiError> {
    let (snapshot, connection) = connected(tracker, store)?;
    let mut pickers = tracker.pickers(store)?;
    let store = lock(store);
    connection.ensure_same_tracker(&store)?;
    let hidden: std::collections::HashSet<_> = store
        .time_customer_booking_preferences(snapshot.user_id)?
        .into_iter()
        .filter_map(|preference| {
            preference
                .hidden_from_picker
                .then_some(preference.customer_id)
        })
        .collect();
    pickers
        .customers
        .retain(|customer| !hidden.contains(&customer.id));
    pickers
        .projects
        .retain(|project| !hidden.contains(&project.customer_id));
    let projects: std::collections::HashSet<_> =
        pickers.projects.iter().map(|project| project.id).collect();
    pickers
        .subprojects
        .retain(|subproject| projects.contains(&subproject.project_id));
    Ok(pickers)
}

/// Saved local preferences for the connected login; no Clockodo request is
/// needed, so stale values can still be cleared when picker data is unavailable.
pub fn customer_booking_preferences(
    store: &Mutex<Store>,
) -> Result<Vec<CustomerBookingPreference>, ApiError> {
    let store = lock(store);
    let user_id = store
        .time_tracker()?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?
        .user_id;
    Ok(store
        .time_customer_booking_preferences(user_id)?
        .into_iter()
        .map(CustomerBookingPreference::from)
        .collect())
}

/// Sets a Project default. `None` explicitly means No project.
pub fn set_customer_project_default(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    customer_id: i64,
    project_id: Option<i64>,
) -> Result<(), ApiError> {
    let (snapshot, connection, pickers) = fresh_preference_pickers(tracker, store)?;
    let customer = pickers
        .customers
        .iter()
        .find(|customer| customer.id == customer_id)
        .ok_or_else(|| ApiError::validation("that Customer is not currently bookable"))?;
    let project = project_id
        .map(|id| {
            pickers
                .projects
                .iter()
                .find(|project| project.id == id && project.customer_id == customer_id)
                .ok_or_else(|| {
                    ApiError::validation("that Project is not bookable for this Customer")
                })
        })
        .transpose()?;
    let store = lock(store);
    connection.ensure_same_tracker_generation(&store)?;
    store.set_time_customer_project_default(
        snapshot.user_id,
        customer_id,
        &customer.name,
        project_id,
        project.map(|project| project.name.as_str()),
    )?;
    Ok(())
}

/// Clears a Project default without requiring fresh picker data, so stale
/// saved values remain recoverable while Clockodo is unavailable.
pub fn clear_customer_project_default(
    store: &Mutex<Store>,
    customer_id: i64,
) -> Result<(), ApiError> {
    let store = lock(store);
    let user_id = store
        .time_tracker()?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?
        .user_id;
    store.clear_time_customer_project_default(user_id, customer_id)?;
    Ok(())
}

pub fn set_customer_service_default(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    customer_id: i64,
    service_id: i64,
) -> Result<(), ApiError> {
    let (snapshot, connection, pickers) = fresh_preference_pickers(tracker, store)?;
    let customer = pickers
        .customers
        .iter()
        .find(|customer| customer.id == customer_id)
        .ok_or_else(|| ApiError::validation("that Customer is not currently bookable"))?;
    let service = pickers
        .services
        .iter()
        .find(|service| service.id == service_id)
        .ok_or_else(|| ApiError::validation("that Service is not currently bookable"))?;
    let store = lock(store);
    connection.ensure_same_tracker_generation(&store)?;
    store.set_time_customer_service_default(
        snapshot.user_id,
        customer_id,
        &customer.name,
        service_id,
        &service.name,
    )?;
    Ok(())
}

pub fn clear_customer_service_default(
    store: &Mutex<Store>,
    customer_id: i64,
) -> Result<(), ApiError> {
    let store = lock(store);
    let user_id = store
        .time_tracker()?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?
        .user_id;
    store.clear_time_customer_service_default(user_id, customer_id)?;
    Ok(())
}

pub fn set_customer_hidden_from_picker(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    customer_id: i64,
    hidden_from_picker: bool,
) -> Result<(), ApiError> {
    let (snapshot, connection, existing) = {
        let store = lock(store);
        let snapshot = store
            .time_tracker()?
            .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?;
        let connection = tracker
            .connection(&store)?
            .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?;
        let existing = store.time_customer_booking_preference(snapshot.user_id, customer_id)?;
        (snapshot, connection, existing)
    };
    if let Some(existing) = existing {
        let store = lock(store);
        connection.ensure_same_tracker_generation(&store)?;
        store.set_time_customer_hidden_from_picker(
            snapshot.user_id,
            customer_id,
            &existing.customer,
            hidden_from_picker,
        )?;
        return Ok(());
    }

    let pickers = tracker.fresh_pickers(store)?;
    let customer = pickers
        .customers
        .iter()
        .find(|customer| customer.id == customer_id)
        .ok_or_else(|| ApiError::validation("that Customer is not currently bookable"))?;
    let store = lock(store);
    connection.ensure_same_tracker_generation(&store)?;
    store.set_time_customer_hidden_from_picker(
        snapshot.user_id,
        customer_id,
        &customer.name,
        hidden_from_picker,
    )?;
    Ok(())
}

fn require_connection<'a>(
    tracker: &'a TimeTracker,
    store: &Mutex<Store>,
) -> Result<Connection<'a>, ApiError> {
    let store = lock(store);
    tracker
        .connection(&store)?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))
}

fn connected<'a>(
    tracker: &'a TimeTracker,
    store: &Mutex<Store>,
) -> Result<(store::StoredTimeTracker, Connection<'a>), ApiError> {
    let store = lock(store);
    let snapshot = store
        .time_tracker()?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?;
    let connection = tracker
        .connection(&store)?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?;
    Ok((snapshot, connection))
}

fn fresh_preference_pickers<'a>(
    tracker: &'a TimeTracker,
    store: &Mutex<Store>,
) -> Result<(store::StoredTimeTracker, Connection<'a>, Pickers), ApiError> {
    let (snapshot, connection) = connected(tracker, store)?;
    let pickers = tracker.fresh_pickers(store)?;
    Ok((snapshot, connection, pickers))
}

impl Connection<'_> {
    /// Refuses unless this is still the connected login, as a save error.
    fn ensure_same_tracker(&self, store: &Store) -> Result<(), ApiError> {
        self.ensure_current(
            store,
            ErrorKind::NeedsLogin,
            "the connected Time tracker changed; reload settings and try again",
        )
    }

    /// Refuses unless this is still the connected login: a replaced login
    /// needs login again, while a reconnect of the same one is a save error.
    fn ensure_same_tracker_generation(&self, store: &Store) -> Result<(), ApiError> {
        if self.is_current(store)? {
            return Ok(());
        }
        if !self.is_same_login(store)? {
            return Err(ApiError::new(
                ErrorKind::NeedsLogin,
                "the connected Time tracker changed; reload settings and try again",
            ));
        }
        Err(ApiError::new(
            ErrorKind::Validation,
            "Clockodo was reconnected while saving; reload the settings and try again",
        ))
    }

    fn ensure_current(
        &self,
        store: &Store,
        kind: ErrorKind,
        message: &str,
    ) -> Result<(), ApiError> {
        if self.is_current(store)? {
            return Ok(());
        }
        Err(ApiError::new(kind, message))
    }
}

/// The Tracking mapping to pre-fill the dialog with: the connected
/// login's for `category`; none while nothing is connected.
pub fn suggestion(store: &Store, category: &str) -> Result<Option<Suggestion>, ApiError> {
    Ok(store.tracking_mapping(category)?.map(|mapping| Suggestion {
        choice: Choice {
            customer_id: mapping.customer_id,
            project_id: mapping.project_id,
            subproject_id: mapping.subproject_id,
            service_id: mapping.service_id,
            billable: mapping.billable,
        },
        customer: mapping.customer,
        project: mapping.project,
        subproject: mapping.subproject,
        service: mapping.service,
    }))
}

/// The Choice of the most recent successful booking, pre-filling a
/// booking without a mapping (#126). Stale ids
/// are the caller's to fall back on, as with a Tracking mapping.
pub fn last_used_choice(store: &Store) -> Result<Option<Choice>, ApiError> {
    Ok(store.last_used_choice()?.map(|choice| Choice {
        customer_id: choice.customer_id,
        project_id: choice.project_id,
        subproject_id: choice.subproject_id,
        service_id: choice.service_id,
        billable: choice.billable,
    }))
}

/// Books one Time entry, once. A choice Clockodo no longer offers is
/// refused (`staleMapping`). On success the entry joins the lane,
/// the choice becomes the Tracking mapping of the booking's Category, if
/// it names one, and the last-used Choice.
pub fn book(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    booking: &Booking,
) -> Result<Booked, ApiError> {
    logging::outcome(
        Category::Tracking,
        Operation::new("book"),
        Level::Info,
        || {
            let connection = require_connection(tracker, store)?;
            connection.exclusively(|| {
                let booked = book_locked(tracker, store, booking, &connection).inspect_err(
                    undo::unknown(store, ActionKind::BookEntry, &booking.text, &connection),
                )?;
                saved(
                    tracker,
                    store,
                    (None, booked),
                    &booking.covered,
                    &booking.zone,
                    &connection,
                )
            })
        },
        |booked| vec![Field::Id("entry", booked.entry.id)],
    )
}

/// Finishes a save, one action with the covered entries it deletes: only a
/// write that landed gets here, so a failed one deletes nothing (#616).
fn saved(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    (before, after): (Option<StoredTimeEntry>, StoredTimeEntry),
    covered: &[i64],
    zone: &str,
    connection: &Connection<'_>,
) -> Result<Booked, ApiError> {
    let mut changes = vec![undo::Change {
        before,
        after: Some(after.clone()),
        refuses: None,
    }];
    let mut outcome = Covered::default();
    let mut unknown = None;
    for &entry_id in covered {
        match delete_time_entry_locked(tracker, store, entry_id, zone, connection) {
            Ok(gone) => {
                outcome.deleted.push(entry_id);
                changes.push(gone);
            }
            Err(err) => {
                if err.kind == ErrorKind::BookingUncertain {
                    unknown = cached(store, entry_id)?;
                }
                outcome.failure = Some(CoveredFailure {
                    entry_id,
                    message: err.message,
                });
                break;
            }
        }
    }
    let undo = undo::saved(store, &after, changes, connection)?;
    if let Some(entry) = &unknown {
        undo::irreversible(
            store,
            ActionKind::DeleteEntry,
            undo::title(entry),
            connection,
        );
    }
    let color = lock(store).effective_time_customer_color(after.customer_id)?;
    Ok(Booked {
        entry: views::time_entry_view(after, i64::MIN..i64::MAX, color)?,
        covered: (!covered.is_empty()).then_some(outcome),
        undo: undo.filter(|_| unknown.is_none()),
    })
}

/// [`book`], holding the tracker's exclusive lock.
fn book_locked(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    booking: &Booking,
    connection: &Connection<'_>,
) -> Result<StoredTimeEntry, ApiError> {
    connection.ensure_same_tracker(&lock(store))?;
    let (since, until) = span_of(&booking.start, &booking.end)?;
    // The Category only names the Tracking mapping to keep; a booking
    // without one keeps none.
    let category = booking.category.as_deref().map(str::trim);
    if category == Some("") {
        return Err(ApiError::validation("the Category must not be empty"));
    }
    // Entries before the edit lock refuse writes before any request
    // goes out (#126); the lock as last read at connect lives in the
    // store, so pre-flight needs no extra call.
    locked_out(store, since, &booking.zone)?;
    // The recheck bypasses the picker cache with a fresh fetch (#127),
    // which also reseeds it with what Clockodo offers now.
    let picker_tracker = lock(store)
        .time_tracker()?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?;
    let pickers = tracker.fresh_pickers(store)?;
    connection.ensure_same_tracker(&lock(store))?;
    let mapping = named(&booking.choice, &pickers)?;
    // The Absence guard reads its span fresh too (#268): the week on
    // screen is no proof of what covers the submitted day.
    guard_absence(tracker, store, since, until, &booking.zone, None)?;
    // The guard's own read can take a while: a login replaced meanwhile
    // must not post the old mapping under the new one.
    connection.ensure_same_tracker(&lock(store))?;
    let utc = |at: Timestamp| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let (time_since, time_until) = (utc(since), utc(until));
    let text = Some(booking.text.trim()).filter(|text| !text.is_empty());
    let (created, booked_as) = tracker.create(
        store,
        &NewEntry {
            customers_id: mapping.customer_id,
            projects_id: mapping.project_id,
            subprojects_id: mapping.subproject_id,
            services_id: mapping.service_id,
            billable: u8::from(mapping.billable),
            time_since: &time_since,
            time_until: &time_until,
            text,
        },
    )?;
    if booked_as != picker_tracker.user_id {
        return Err(ApiError::new(
            ErrorKind::BookingUncertain,
            format!(
                "Clockodo created entry #{} under a different login than the booking choices; \
                 check the entry in Clockodo before retrying",
                created.id
            ),
        ));
    }
    let entry = StoredTimeEntry {
        id: created.id,
        since: since.as_second(),
        until: until.as_second(),
        customer: mapping.customer.clone(),
        project: mapping.project.clone(),
        service: mapping.service.clone(),
        text: text.map(str::to_owned),
        billable: created.billable,
        customer_id: Some(mapping.customer_id),
        project_id: mapping.project_id,
        subproject_id: mapping.subproject_id,
        service_id: Some(mapping.service_id),
    };
    let recorded = {
        let mut store = lock(store);
        // Reconnected as someone else (or disconnected) while Clockodo
        // answered: the entry is the previous login's, not this cache's.
        if !connection.is_current(&store)? {
            return Err(ApiError::validation(
                "Clockodo was reconnected while booking: the entry went to the previous login; \
                 check its Time entries in Clockodo",
            ));
        }
        store.record_booking(&entry, category, &mapping)
    };
    if recorded.is_err() {
        // Reconnected meanwhile: adopt and the retry would run under
        // the new login and cache the old user's entry, and file its
        // Category mapping, there — surface the uncertain outcome
        // instead, naming the created entry. Checked before adopting and
        // again under the lock the retry writes in.
        let switched = || {
            ApiError::new(
                ErrorKind::BookingUncertain,
                format!(
                    "Clockodo created entry #{} but the account changed before it could be \
                     recorded locally; refresh the lane instead of booking again",
                    created.id
                ),
            )
        };
        if !connection.is_current(&lock(store))? {
            return Err(switched());
        }
        // Clockodo confirmed the entry but the local write failed:
        // resync the span into the cache and record once more — never
        // surface a retryable failure that invites a duplicate POST.
        let widen = jiff::SignedDuration::from_hours(24);
        let from = since.checked_sub(widen).unwrap_or(Timestamp::MIN);
        let to = until.checked_add(widen).unwrap_or(Timestamp::MAX);
        let _ = tracker.adopt(store, from, to);
        let mut store = lock(store);
        if !connection.is_current(&store)? {
            return Err(switched());
        }
        store
            .record_booking(&entry, category, &mapping)
            .map_err(|_| {
                ApiError::new(
                    ErrorKind::BookingUncertain,
                    format!(
                        "Clockodo created entry #{} but it could not be recorded locally; \
                         refresh the lane instead of booking again",
                        created.id
                    ),
                )
            })?;
    }
    Ok(entry)
}

/// A booking's or edit's instants, parsed and ordered: the one span
/// validation the write paths share.
fn span_of(start: &str, end: &str) -> Result<(Timestamp, Timestamp), ApiError> {
    let instant = |text: &str| {
        text.parse::<Timestamp>()
            .map_err(|_| ApiError::validation(format!("{text:?} is not a time")))
    };
    let (since, until) = (instant(start)?, instant(end)?);
    if until <= since {
        return Err(ApiError::validation("the entry must end after it starts"));
    }
    Ok((since, until))
}

/// The years an Absence read for `since..until` must ask for, by the span's
/// days in `zone`: an Absence is a local calendar date, and the Display
/// zone's year can differ from UTC's at a boundary (#268).
fn absence_years_in(zone: &str, since: Timestamp, until: Timestamp) -> Vec<i64> {
    let tz = jiff::tz::TimeZone::get(zone).unwrap_or(jiff::tz::TimeZone::UTC);
    let year = |at: Timestamp| i64::from(at.to_zoned_datetime(tz.clone()).date().year());
    (year(since).saturating_sub(1)..=year(until)).collect()
}

/// The Absences blocking a work span `since..until` in `zone` (#268): those
/// [`absence_blocks_work`] names on any day the span touches. Every blocker
/// is returned, so the same-Absence exception can tell a move within one
/// Absence from a move that lands on another too.
fn blocking_absences<'a>(
    absences: &'a [StoredAbsence],
    since: Timestamp,
    until: Timestamp,
    zone: &str,
) -> Vec<&'a StoredAbsence> {
    if until <= since {
        return Vec::new();
    }
    let tz = jiff::tz::TimeZone::get(zone).unwrap_or(jiff::tz::TimeZone::UTC);
    let day_of = |at: Timestamp| {
        at.to_zoned_datetime(tz.clone())
            .strftime("%Y-%m-%d")
            .to_string()
    };
    let first = day_of(since);
    // An end exactly at midnight closes the day before, as spans_days counts it.
    let Ok(last) = Timestamp::from_second(until.as_second().saturating_sub(1)).map(day_of) else {
        return Vec::new();
    };
    absences
        .iter()
        .filter(|absence| absence_blocks_work(absence))
        .filter(|absence| absence.since <= last && first <= absence.until)
        .collect()
}

/// A `YYYY-MM-DD` date as `(Dec 21, 2026)`, or `None` when malformed.
fn plain_date(text: &str) -> Option<(String, String)> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = text.split('-');
    let year = parts.next()?.parse::<u32>().ok()?;
    let month = parts.next()?.parse::<usize>().ok()?;
    let day = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || day == 0 {
        return None;
    }
    let name = MONTHS.get(month.checked_sub(1)?)?;
    Some((format!("{name} {day}"), year.to_string()))
}

/// An Absence's span in plain words, as a refusal names it: the same date
/// once, or both ends, sharing a year when they do (`Dec 21 to Dec 23,
/// 2026`).
fn absence_span_text(absence: &StoredAbsence) -> String {
    let (Some((from, from_year)), Some((to, to_year))) =
        (plain_date(&absence.since), plain_date(&absence.until))
    else {
        return if absence.since == absence.until {
            absence.since.clone()
        } else {
            format!("{} to {}", absence.since, absence.until)
        };
    };
    if absence.since == absence.until {
        format!("{from}, {from_year}")
    } else if from_year == to_year {
        format!("{from} to {to}, {from_year}")
    } else {
        format!("{from}, {from_year} to {to}, {to_year}")
    }
}

/// Refuses work on a non-working Absence (#268): the Absences covering the
/// submitted span are read fresh first, never trusted from the shown week.
/// Updating an entry whose new span is covered only by Absences it already
/// lay on stays allowed; a copy never inherits the exception.
fn guard_absence(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    since: Timestamp,
    until: Timestamp,
    zone: &str,
    current: Option<&StoredTimeEntry>,
) -> Result<(), ApiError> {
    let years = absence_years_in(zone, since, until);
    let absences = tracker.fresh_absences(store, &years)?;
    let blockers = blocking_absences(&absences, since, until, zone);
    let Some(first) = blockers.first() else {
        return Ok(());
    };
    let existing = current
        .and_then(|entry| {
            Timestamp::from_second(entry.since)
                .ok()
                .zip(Timestamp::from_second(entry.until).ok())
        })
        .map(|(from, to)| blocking_absences(&absences, from, to, zone))
        .unwrap_or_default();
    // Only a move that stays within what already blocked the entry: a span
    // newly reaching another Absence is refused even if one is shared.
    let named = blockers
        .iter()
        .find(|blocker| !existing.iter().any(|one| one.id == blocker.id))
        .copied()
        .unwrap_or(*first);
    if blockers
        .iter()
        .all(|blocker| existing.iter().any(|one| one.id == blocker.id))
    {
        return Ok(());
    }
    Err(ApiError::new(
        ErrorKind::DoubleBooking,
        format!(
            "Cannot book work on {}: {}",
            absence_span_text(named),
            absence_type_label(named.absence_type)
        ),
    ))
}

/// The day (`YYYY-MM-DD`) an instant falls on in `zone`; ISO dates
/// compare lexicographically, which is all the lock checks need. An
/// unknown zone name falls back to UTC rather than refusing the write.
fn day_in(seconds: i64, zone: &str) -> String {
    let tz = jiff::tz::TimeZone::get(zone).unwrap_or(jiff::tz::TimeZone::UTC);
    Timestamp::from_second(seconds)
        .map(|at| at.to_zoned_datetime(tz).strftime("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// Whether `since..until` touches more than one day in `zone`,
/// counting an end exactly at midnight as belonging to the day it
/// closes (#126 review): 23:00–00:00 is single-day, 23:30–00:30 not.
fn spans_days(since: i64, until: i64, zone: &str) -> bool {
    day_in(since, zone) != day_in(until.saturating_sub(1), zone)
}

/// The core-side half of the single-day invariant (#126), the one check
/// edits and deletes share: a span touching more than one day in the
/// Display zone is refused. Booking is not checked here: the week view
/// alone decides what may be booked, so an Event's overnight span books
/// as it always has (#406).
fn ensure_single_day(since: i64, until: i64, zone: &str) -> Result<(), ApiError> {
    if spans_days(since, until, zone) {
        return Err(ApiError::validation(
            "a Time entry cannot span more than a day",
        ));
    }
    Ok(())
}

/// Whether a `YYYY-MM-DD` day falls before the edit lock, when known.
fn before_lock(day: &str, lock: Option<&str>) -> bool {
    lock.is_some_and(|lock| day < lock)
}

/// Refuses a write starting before the edit lock, when one is known.
fn locked_out(store: &Mutex<Store>, at: Timestamp, zone: &str) -> Result<(), ApiError> {
    let lock = lock(store).edit_lock()?;
    let day = day_in(at.as_second(), zone);
    if let Some(lock) = lock.filter(|lock| before_lock(&day, Some(lock))) {
        return Err(ApiError::validation(format!(
            "entries before {lock} are locked by the edit lock"
        )));
    }
    Ok(())
}

/// The core-side half of the single-day invariant (#126): a cached
/// entry spanning two days in the Display zone, or starting before
/// the edit lock, is refused edits and deletes alike — the UI shows
/// the same reasons read-only, but the invariant must not depend on
/// the popover.
fn editable(entry: &StoredTimeEntry, edit_lock: Option<&str>, zone: &str) -> Result<(), ApiError> {
    ensure_single_day(entry.since, entry.until, zone)?;
    // No id check: an entry cached before its ids were stored carries
    // none, but an edit supplies a fresh choice and a delete needs
    // only the id — refusing either would strand such rows forever.
    unlocked(entry.since, edit_lock, zone)
}

/// Refuses an entry that starts before the edit lock.
fn unlocked(since: i64, edit_lock: Option<&str>, zone: &str) -> Result<(), ApiError> {
    if before_lock(&day_in(since, zone), edit_lock) {
        return Err(ApiError::validation(format!(
            "this entry is before the edit lock ({})",
            edit_lock.unwrap_or_default()
        )));
    }
    Ok(())
}

/// The cached entry `id`, if the lane holds it.
fn cached(store: &Mutex<Store>, id: i64) -> Result<Option<StoredTimeEntry>, ApiError> {
    Ok(lock(store)
        .time_entries_overlapping(i64::MIN, i64::MAX)?
        .into_iter()
        .find(|entry| entry.id == id))
}

/// Replaces Time entry `entry_id`'s fields in Clockodo, once (#126):
/// the same recheck, errors and lost-answer resync as booking, but no
/// Tracking mapping or last-used choice is written — editing is not
/// booking.
pub fn update_time_entry(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    edit: &EntryEdit,
) -> Result<Booked, ApiError> {
    logging::outcome(
        Category::Tracking,
        Operation::new("update_entry"),
        Level::Info,
        || {
            let connection = require_connection(tracker, store)?;
            connection.exclusively(|| {
                let (before, after) =
                    update_time_entry_locked(tracker, store, edit, &connection).inspect_err(
                        undo::unknown(store, ActionKind::EditEntry, &edit.text, &connection),
                    )?;
                saved(
                    tracker,
                    store,
                    (Some(before), after),
                    &edit.covered,
                    &edit.zone,
                    &connection,
                )
            })
        },
        |booked| vec![Field::Id("entry", booked.entry.id)],
    )
}

/// [`update_time_entry`], holding the tracker's exclusive lock: the entry
/// before and after.
fn update_time_entry_locked(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    edit: &EntryEdit,
    connection: &Connection<'_>,
) -> Result<(StoredTimeEntry, StoredTimeEntry), ApiError> {
    connection.ensure_same_tracker(&lock(store))?;
    let (since, until) = span_of(&edit.start, &edit.end)?;
    // The single-day invariant binds the new span, not only the entry
    // being edited: an edit never creates a multi-day entry (#126).
    ensure_single_day(since.as_second(), until.as_second(), &edit.zone)?;
    let current = cached(store, edit.entry_id)?
        .ok_or_else(|| ApiError::validation("this Time entry is not in the lane"))?;
    let edit_lock = lock(store).edit_lock()?;
    editable(&current, edit_lock.as_deref(), &edit.zone)?;
    locked_out(store, since, &edit.zone)?;
    if !matches_snapshot(&current, &edit.expected)? {
        return Err(ApiError::validation(
            "this Time entry changed since it was loaded; refresh and try again",
        ));
    }
    // The entry and its user are one snapshot: a reconnect during the
    // picker fetch must not send the old user's ids under the new
    // login (#126 review).
    let pickers = tracker.fresh_pickers(store)?;
    connection.ensure_current(
        &lock(store),
        ErrorKind::Validation,
        "Clockodo was reconnected while saving: pick the entry up again",
    )?;
    // Moving work onto a non-working Absence is refused here, not only in
    // the dialog (#268); an entry already on that same Absence stays editable.
    // A text-only edit keeps the span, so the same-Absence exception covers
    // it without a fresh Absence read.
    if current.since != since.as_second() || current.until != until.as_second() {
        guard_absence(tracker, store, since, until, &edit.zone, Some(&current))?;
    }
    // The guard's own read can take a while: a login replaced meanwhile
    // must not send the old mapping under the new one.
    connection.ensure_current(
        &lock(store),
        ErrorKind::Validation,
        "Clockodo was reconnected while saving: pick the entry up again",
    )?;
    let mapping = match named(&edit.choice, &pickers) {
        Ok(mapping) => mapping,
        // If Clockodo has since archived the existing project or service,
        // the entry's current ids and names are the only honest fallback:
        // this edit keeps its existing identity (#126 review).
        Err(err) if err.kind == ErrorKind::StaleMapping => {
            // Only an unchanged identity falls back to the cached entry:
            // a requested replacement that went stale must surface as
            // StaleMapping, never silently book the old choice (#126 review).
            let same_identity = current.customer_id == Some(edit.choice.customer_id)
                && current.project_id == edit.choice.project_id
                && current.subproject_id == edit.choice.subproject_id
                && current.service_id == Some(edit.choice.service_id);
            match (same_identity, current.customer_id, current.service_id) {
                (true, Some(customer_id), Some(service_id)) => StoredMapping {
                    customer_id,
                    customer: current.customer.clone(),
                    project_id: current.project_id,
                    project: current.project.clone(),
                    subproject_id: current.subproject_id,
                    subproject: current.subproject_id.and_then(|id| {
                        pickers
                            .subprojects
                            .iter()
                            .find(|sub| sub.id == id)
                            .map(|sub| sub.name.clone())
                    }),
                    service_id,
                    service: current.service.clone(),
                    billable: edit.choice.billable,
                },
                _ => return Err(err),
            }
        }
        Err(err) => return Err(err),
    };
    let utc = |at: Timestamp| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let (time_since, time_until) = (utc(since), utc(until));
    let text = Some(edit.text.trim()).filter(|text| !text.is_empty());
    // The tracker answers with the user the PUT went out as; the
    // connection check below covers the cache, so only the entry is kept.
    let (created, _) = tracker.update(
        store,
        edit.entry_id,
        &NewEntry {
            customers_id: mapping.customer_id,
            projects_id: mapping.project_id,
            subprojects_id: mapping.subproject_id,
            services_id: mapping.service_id,
            billable: u8::from(mapping.billable),
            time_since: &time_since,
            time_until: &time_until,
            text,
        },
        &current,
    )?;
    let entry = StoredTimeEntry {
        id: edit.entry_id,
        since: since.as_second(),
        until: until.as_second(),
        customer: mapping.customer.clone(),
        project: mapping.project.clone(),
        service: mapping.service.clone(),
        text: text.map(str::to_owned),
        billable: created.billable,
        customer_id: Some(mapping.customer_id),
        project_id: mapping.project_id,
        subproject_id: mapping.subproject_id,
        service_id: Some(mapping.service_id),
    };
    let mut store = lock(store);
    // Reconnected as someone else while the PUT was in flight: this
    // answer is the previous login's and must not enter this cache.
    if !connection.is_current(&store)? {
        return Err(ApiError::validation(
            "Clockodo was reconnected while saving: the change went to the previous login; \
             check its Time entries in Clockodo",
        ));
    }
    store.record_update(&entry)?;
    Ok((current, entry))
}

fn matches_snapshot(
    current: &StoredTimeEntry,
    expected: &TimeEntrySnapshot,
) -> Result<bool, ApiError> {
    let (since, until) = span_of(&expected.start, &expected.end)?;
    Ok(current.id == expected.id
        && current.since == since.as_second()
        && current.until == until.as_second()
        && current.customer == expected.customer
        && current.project == expected.project
        && current.service == expected.service
        && current.text == expected.text
        && current.billable == expected.billable
        && current.customer_id == expected.customer_id
        && current.project_id == expected.project_id
        && current.subproject_id == expected.subproject_id
        && current.service_id == expected.service_id)
}

/// Deletes Time entry `entry_id` from the Time tracker and the lane
/// (#126). Multi-day and locked entries refuse here as they do edits.
/// Answers with the action Undo would reverse.
pub fn delete_time_entry(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    entry_id: i64,
    zone: &str,
) -> Result<Option<u32>, ApiError> {
    logging::outcome(
        Category::Tracking,
        Operation::new("delete_entry"),
        Level::Info,
        || {
            let connection = require_connection(tracker, store)?;
            connection.exclusively(|| {
                let title =
                    cached(store, entry_id)?.map_or_else(String::new, |entry| undo::title(&entry));
                let gone = delete_time_entry_locked(tracker, store, entry_id, zone, &connection)
                    .inspect_err(undo::unknown(
                        store,
                        ActionKind::DeleteEntry,
                        &title,
                        &connection,
                    ))?;
                undo::deleted(store, gone, &connection)
            })
        },
        |_| vec![Field::Id("entry", entry_id)],
    )
}

/// [`delete_time_entry`], holding the tracker's exclusive lock: what it did,
/// with the entry as Clockodo had it last.
fn delete_time_entry_locked(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    entry_id: i64,
    zone: &str,
    connection: &Connection<'_>,
) -> Result<undo::Change, ApiError> {
    connection.ensure_same_tracker(&lock(store))?;
    let current = cached(store, entry_id)?
        .ok_or_else(|| ApiError::validation("this Time entry is not in the lane"))?;
    let edit_lock = lock(store).edit_lock()?;
    editable(&current, edit_lock.as_deref(), zone)?;
    // Undo books it again with what Clockodo has, not with what the lane
    // showed. One that moved away is deleted all the same.
    // It may have changed in Clockodo since the lane showed it: the edit
    // lock and the single day go by what it is now.
    let on_bill = |billed: bool| billed.then_some(Refusal::Billed);
    let (gone, refuses) = match tracker.live(store, &current)? {
        Live::There { entry, billed } => (entry, on_bill(billed)),
        Live::Elsewhere {
            billed,
            since,
            entry,
        } => {
            let since = since.unwrap_or(current.since);
            unlocked(since, edit_lock.as_deref(), zone)?;
            match entry {
                Some(entry) if entry.customer.is_empty() => (
                    StoredTimeEntry {
                        customer: current.customer,
                        project: current.project,
                        service: current.service,
                        ..entry
                    },
                    on_bill(billed),
                ),
                Some(entry) => (entry, on_bill(billed)),
                // A lump sum or a running clock: nothing tca can book.
                None => (current, on_bill(billed).or(Some(Refusal::Unsupported))),
            }
        }
        Live::Gone => (current, None),
    };
    editable(&gone, edit_lock.as_deref(), zone)?;
    connection.ensure_same_tracker(&lock(store))?;
    // The DELETE reconciles its own lost answer under its login.
    tracker.delete(store, entry_id)?;
    // Reconnected as someone else while the DELETE was in flight: this
    // cache is a different account's and keeps its own rows.
    let mut store = lock(store);
    if !connection.is_current(&store)? {
        return Err(ApiError::validation(
            "Clockodo was reconnected while deleting: the entry was deleted from the previous login; \
             check its Time entries in Clockodo",
        ));
    }
    store.remove_time_entry(entry_id)?;
    Ok(undo::Change {
        before: Some(gone),
        after: None,
        refuses,
    })
}

/// One Absence booking (#128): a span of plain calendar dates for the
/// signed-in login only. `end_date` absent means a single day; the
/// hour-based overtime reduction carries `count_hours` instead of a
/// half day; a sick note travels only for the sick-day types. No
/// approval status is ever sent — the tracker assigns it.
#[derive(specta::Type, Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AbsenceBooking {
    /// Clockodo's fixed AbsenceType enum (1–15).
    pub absence_type: i64,
    /// `YYYY-MM-DD` calendar dates, no times and no zone (#128).
    pub start_date: String,
    #[serde(default)]
    pub end_date: Option<String>,
    #[serde(default)]
    pub half_day: bool,
    #[serde(default)]
    pub count_hours: Option<f64>,
    #[serde(default)]
    pub sick_note: bool,
    /// The private note: only the user and absence admins see it.
    #[serde(default)]
    pub note: String,
    /// The note co-workers see.
    #[serde(default)]
    pub public_note: String,
    /// The Clockodo login the form opened under: a booking is refused,
    /// not sent, once a reconnect replaced it (the form's day may wait
    /// behind a running tracker operation).
    #[serde(default)]
    pub expected_login: Option<String>,
}

/// A validated Absence booking, normalized for the wire.
struct ValidAbsence {
    since: String,
    until: Option<String>,
    absence_type: i64,
    half_day: bool,
    count_hours: Option<f64>,
    sick_note: bool,
    note: Option<String>,
    public_note: Option<String>,
}

/// The day a booking names, or a field-named refusal: dates are plain
/// calendar dates (`YYYY-MM-DD`), never date-times, so an Absence
/// cannot shift by a day with the Display zone (#128).
fn absence_date(text: &str, field: &str) -> Result<jiff::civil::Date, ApiError> {
    let invalid = || ApiError::validation(format!("{field} {text:?} is not a valid date"));
    let digits = text.len() == 10
        && text.as_bytes()[4] == b'-'
        && text.as_bytes()[7] == b'-'
        && text
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    if !digits {
        return Err(invalid());
    }
    text.parse().map_err(|_| invalid())
}

/// Validates an Absence booking before any tracker call (#128):
/// end not before start, end in the start's year, half-day only for a
/// single day, hours within the tracker's bounds (0.01–1000) for
/// overtime reduction only, a sick note only for a sick day or a sick
/// day of a child, and a note within the tracker's length. Every
/// refusal names its field.
fn validated_absences(booking: &AbsenceBooking) -> Result<ValidAbsence, ApiError> {
    let since = absence_date(&booking.start_date, "start date")?;
    let end_text = booking
        .end_date
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    let until = match end_text {
        Some(text) => absence_date(text, "end date")?,
        None => since,
    };
    let absence_type = booking.absence_type;
    if !ABSENCE_TYPES.contains(&absence_type) {
        return Err(ApiError::validation(
            "type: choose an Absence type Clockodo offers",
        ));
    }
    if until < since {
        return Err(ApiError::validation("end date is before the start date"));
    }
    if until.year() != since.year() {
        return Err(ApiError::validation(
            "end date must be in the same calendar year as the start date; \
             book each year separately",
        ));
    }
    let multi_day = until > since;
    if booking.half_day && is_hour_based(absence_type) {
        return Err(ApiError::validation(
            "overtime reduction is booked in hours, not as a half day",
        ));
    }
    if booking.half_day && multi_day {
        return Err(ApiError::validation(
            "half day can only be booked for a single day: clear the half-day \
             choice or book one day at a time",
        ));
    }
    let count_hours = if is_hour_based(absence_type) {
        match booking.count_hours {
            None => {
                return Err(ApiError::validation(
                    "hours: enter the number of hours of overtime reduction",
                ));
            }
            Some(hours) if !hours.is_finite() || !(0.01..=1000.0).contains(&hours) => {
                return Err(ApiError::validation(
                    "hours: enter a number of hours between 0.01 and 1000",
                ));
            }
            Some(hours) => Some(hours),
        }
    } else if booking.count_hours.is_some() {
        return Err(ApiError::validation(
            "hours only apply to overtime reduction",
        ));
    } else {
        None
    };
    if booking.sick_note && !allows_sick_note(absence_type) {
        return Err(ApiError::validation(
            "a sick note can only be recorded for a sick day or a sick day of a child",
        ));
    }
    let read_note = |text: &str, field: &str| -> Result<Option<String>, ApiError> {
        let text = text.trim();
        if text.chars().count() > 512 {
            return Err(ApiError::validation(format!(
                "{field} is too long: at most 512 characters"
            )));
        }
        Ok((!text.is_empty()).then(|| text.to_owned()))
    };
    let note = read_note(&booking.note, "note")?;
    let public_note = read_note(&booking.public_note, "public note")?;
    Ok(ValidAbsence {
        since: booking.start_date.clone(),
        until: end_text.map(str::to_owned),
        absence_type,
        half_day: booking.half_day,
        count_hours,
        sick_note: booking.sick_note,
        note,
        public_note,
    })
}

/// Books one Absence for the signed-in login (#128), once: validated
/// core-side first, then an awaited POST that is never blindly
/// retried. The tracker assigns the approval status; what it stored
/// is the answer. On success the Absence joins the cache, so the lane
/// shows it offline too. Colleagues are never booked: the login is
/// always the connected tracker's own.
pub fn book_absence(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    booking: &AbsenceBooking,
) -> Result<AbsenceView, ApiError> {
    logging::outcome(
        Category::Tracking,
        Operation::new("book_absence"),
        Level::Info,
        || {
            // Validation comes first: it neither needs a login nor the lock.
            let valid = validated_absences(booking)?;
            let connection = require_connection(tracker, store)?;
            connection.exclusively(|| {
                let kind = ActionKind::BookAbsence;
                let absence = book_absence_locked(tracker, store, booking, valid, &connection)
                    .inspect_err(undo::unknown(store, kind, "", &connection))?;
                undo::irreversible(store, kind, String::new(), &connection);
                Ok(absence)
            })
        },
        |absence| vec![Field::Id("absence", absence.id)],
    )
}

/// [`book_absence`], holding the tracker's exclusive lock.
fn book_absence_locked(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    booking: &AbsenceBooking,
    valid: ValidAbsence,
    connection: &Connection<'_>,
) -> Result<AbsenceView, ApiError> {
    if !connection.is_current(&lock(store))? {
        return Err(ApiError::validation(
            "Clockodo was reconnected while booking; nothing was sent, try again",
        ));
    }
    // Read after the lock: another operation may have held it while a
    // reconnect happened, so compare with the login the form opened under.
    let current = lock(store).time_tracker()?;
    if let Some(expected) = &booking.expected_login
        && current.as_ref().map(|now| &now.email) != Some(expected)
    {
        return Err(ApiError::validation(
            "Clockodo was reconnected while booking; nothing was sent, try again",
        ));
    }
    let booked_for = current.map(|now| now.user_id);
    let (made, booked_as) = tracker.create_absence(
        store,
        &NewAbsence {
            since: valid.since.clone(),
            until: valid.until.clone(),
            absence_type: valid.absence_type,
            half_day: valid.half_day,
            count_hours: valid.count_hours,
            sick_note: valid.sick_note,
            note: valid.note.clone(),
            public_note: valid.public_note.clone(),
        },
        booked_for,
    )?;
    if booked_for != Some(booked_as) {
        return Err(ApiError::new(
            ErrorKind::BookingUncertain,
            format!(
                "Clockodo created Absence #{} under a different login; \
                 check its Absences in Clockodo before booking again",
                made.id
            ),
        ));
    }
    let recorded = {
        let mut store = lock(store);
        if !connection.is_current(&store)? {
            return Err(ApiError::new(
                ErrorKind::BookingUncertain,
                format!(
                    "Clockodo created Absence #{} but the account changed before it could be \
                     recorded locally; refresh the lane instead of booking again",
                    made.id
                ),
            ));
        }
        store.record_absence(&made)
    };
    if recorded.is_err() {
        // Clockodo confirmed the Absence but the local write failed:
        // resync its year into the cache and record once more — never
        // surface a retryable failure that invites a duplicate POST.
        // fresh_absences writes nothing when the login changed meanwhile,
        // and the retry checks the same under its own lock, so the
        // previous login's Absence never enters the new login's cache.
        let year: i64 = valid.since[..4].parse().unwrap_or(0);
        let _ = tracker.fresh_absences(store, &[year]);
        let mut store = lock(store);
        if !connection.is_current(&store)? {
            return Err(ApiError::new(
                ErrorKind::BookingUncertain,
                format!(
                    "Clockodo created Absence #{} but the account changed before it could be \
                     recorded locally; refresh the lane instead of booking again",
                    made.id
                ),
            ));
        }
        // The adopted row may already be there, and newer (approved since
        // the POST): never overwrite it with the POST's older status.
        if store
            .absences_overlapping(&made.since, &made.until)?
            .iter()
            .all(|one| one.id != made.id)
        {
            store.record_absence(&made).map_err(|_| {
                ApiError::new(
                    ErrorKind::BookingUncertain,
                    format!(
                        "Clockodo created Absence #{} but it could not be recorded locally; \
                         refresh the lane instead of booking again",
                        made.id
                    ),
                )
            })?;
        }
    }
    // The cache's row is what the lane shows, and recovery may have adopted
    // a newer one (approved since the POST): the answer never claims the
    // POST's older status over it.
    let stored = lock(store)
        .absences_overlapping(&made.since, &made.until)?
        .into_iter()
        .find(|one| one.id == made.id)
        .unwrap_or(made);
    Ok(views::absence_view(stored))
}

/// `choice` with the names Clockodo lists for it now, or `staleMapping`
/// when it no longer offers one of them: archived, completed, moved, or
/// no longer the user's to book on.
fn named(choice: &Choice, pickers: &Pickers) -> Result<StoredMapping, ApiError> {
    let stale = |what: &str| {
        ApiError::new(
            ErrorKind::StaleMapping,
            format!("Clockodo no longer offers this {what}; pick another"),
        )
    };
    let customer = pickers
        .customers
        .iter()
        .find(|customer| customer.id == choice.customer_id)
        .ok_or_else(|| stale("customer"))?;
    let project = choice
        .project_id
        .map(|id| {
            pickers
                .projects
                .iter()
                .find(|project| project.id == id && project.customer_id == customer.id)
                .ok_or_else(|| stale("project"))
        })
        .transpose()?;
    let subproject = choice
        .subproject_id
        .map(|id| {
            pickers
                .subprojects
                .iter()
                .find(|sub| Some(sub.project_id) == choice.project_id && sub.id == id)
                .ok_or_else(|| stale("subproject"))
        })
        .transpose()?;
    // The service must still be assigned at the most specific level that
    // names any (#127): a globally active service Clockodo has since
    // deselected for this combination is stale, not bookable.
    let assigned = [
        subproject.map(|level| level.service_assignments.as_slice()),
        project.map(|level| level.service_assignments.as_slice()),
        Some(customer.service_assignments.as_slice()),
    ]
    .into_iter()
    .flatten()
    .find(|assignments| !assignments.is_empty());
    if assigned.is_some_and(|allowed| !allowed.contains(&choice.service_id)) {
        return Err(stale("service"));
    }

    let service = pickers
        .services
        .iter()
        .find(|service| service.id == choice.service_id)
        .ok_or_else(|| stale("service"))?;
    Ok(StoredMapping {
        customer_id: customer.id,
        customer: customer.name.clone(),
        project_id: project.map(|project| project.id),
        project: project.map(|project| project.name.clone()),
        subproject_id: subproject.map(|sub| sub.id),
        subproject: subproject.map(|sub| sub.name.clone()),
        service_id: service.id,
        service: service.name.clone(),
        billable: choice.billable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_second()
    }

    /// An end exactly at midnight closes the day before (#126 review).
    #[test]
    fn an_end_at_midnight_is_single_day() {
        assert!(
            ensure_single_day(
                at("2026-12-14T23:00:00Z"),
                at("2026-12-15T00:00:00Z"),
                "UTC"
            )
            .is_ok()
        );
    }

    #[test]
    fn a_span_past_midnight_is_multi_day() {
        assert!(
            ensure_single_day(
                at("2026-12-14T23:30:00Z"),
                at("2026-12-15T00:30:00Z"),
                "UTC"
            )
            .is_err()
        );
    }

    /// 2026-10-25 in Berlin lasts 25 hours (clocks fall back): 24 hours from
    /// local midnight still end on the same day, though the old duration
    /// check refused them.
    #[test]
    fn twenty_four_hours_on_a_twenty_five_hour_day_is_single_day() {
        let since = at("2026-10-24T22:00:00Z"); // 00:00 CEST
        let until = since + 24 * 3_600; // 23:00 CET, still Oct 25
        assert!(ensure_single_day(since, until, "Europe/Berlin").is_ok());
    }

    /// 2026-03-29 in Berlin lasts 23 hours (clocks spring forward): a span
    /// over its midnight is multi-day, however short, though the old
    /// duration check let it through.
    #[test]
    fn a_span_over_midnight_on_a_twenty_three_hour_day_is_multi_day() {
        // 23:00 CEST on Mar 29 to 00:30 CEST on Mar 30: 90 minutes.
        assert!(
            ensure_single_day(
                at("2026-03-29T21:00:00Z"),
                at("2026-03-29T22:30:00Z"),
                "Europe/Berlin"
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::tracking::clockodo::{
        PickCustomer, PickProject, PickService, PickSubproject, Pickers,
    };
    use crate::tracking::store::StoredAbsence;

    fn absence(since: &str, until: &str) -> StoredAbsence {
        StoredAbsence {
            id: 1,
            since: since.into(),
            until: until.into(),
            absence_type: 1,
            status: 1,
            half_day: false,
            count_hours: None,
            sick_note: None,
            note: None,
            public_note: None,
            count_days: None,
        }
    }

    #[test]
    fn spans_parse_and_refuse_bad_or_reversed_instants() {
        let ok = span_of("2026-12-14T08:00:00Z", "2026-12-14T09:00:00Z").unwrap();
        assert_eq!(
            ok.0.as_second(),
            "2026-12-14T08:00:00Z"
                .parse::<Timestamp>()
                .unwrap()
                .as_second()
        );
        let bad = span_of("nope", "2026-12-14T09:00:00Z").unwrap_err();
        assert!(bad.message.contains("not a time"), "{}", bad.message);
        let reversed = span_of("2026-12-14T10:00:00Z", "2026-12-14T09:00:00Z").unwrap_err();
        assert!(
            reversed.message.contains("end after"),
            "{}",
            reversed.message
        );
        assert_eq!(utc_zone(), "UTC");
    }

    #[test]
    fn absences_describe_same_day_same_year_and_cross_year_spans() {
        assert_eq!(
            absence_span_text(&absence("2026-12-21", "2026-12-21")),
            "Dec 21, 2026"
        );
        assert_eq!(
            absence_span_text(&absence("2026-12-21", "2026-12-23")),
            "Dec 21 to Dec 23, 2026"
        );
        assert_eq!(
            absence_span_text(&absence("2026-12-30", "2027-01-02")),
            "Dec 30, 2026 to Jan 2, 2027"
        );
        assert_eq!(absence_span_text(&absence("bad", "bad")), "bad");
        assert_eq!(absence_span_text(&absence("bad", "worse")), "bad to worse");
        assert_eq!(
            plain_date("2026-12-21"),
            Some(("Dec 21".into(), "2026".into()))
        );
        assert_eq!(plain_date("2026-12-21-extra"), None);
        assert_eq!(plain_date("2026-13-01"), None);
        assert_eq!(plain_date("2026-12-00"), None);
    }

    #[test]
    fn blocking_absences_ignores_empty_or_reversed_spans() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        assert!(
            blocking_absences(
                &[absence("2026-12-21", "2026-12-21")],
                at("2026-12-21T10:00:00Z"),
                at("2026-12-21T10:00:00Z"),
                "UTC"
            )
            .is_empty()
        );
        let one = [absence("2026-12-21", "2026-12-21")];
        let blockers = blocking_absences(
            &one,
            at("2026-12-21T08:00:00Z"),
            at("2026-12-21T09:00:00Z"),
            "UTC",
        );
        assert_eq!(blockers.len(), 1);
    }

    #[test]
    fn the_edit_lock_refuses_entries_before_it_and_allows_after() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        store
            .set_time_tracker_then(
                &crate::tracking::store::StoredTimeTracker {
                    email: "ada@example.org".into(),
                    user_id: 1,
                    user_name: "Ada".into(),
                    needs_login: false,
                    edit_lock: Some("2026-12-20".into()),
                    edit_lock_dyn: None,
                },
                true,
                || Ok::<(), crate::store::StoreError>(()),
            )
            .unwrap();
        let store = Mutex::new(store);
        let locked =
            locked_out(&store, "2026-12-19T10:00:00Z".parse().unwrap(), "UTC").unwrap_err();
        assert!(locked.message.contains("2026-12-20"), "{}", locked.message);
        assert!(locked_out(&store, "2026-12-20T10:00:00Z".parse().unwrap(), "UTC").is_ok());
    }

    #[test]
    fn named_choice_maps_names_and_names_what_is_stale() {
        let pickers = Pickers {
            customers: vec![PickCustomer {
                id: 1,
                name: "Acme".into(),
                billable_default: true,
                service_assignments: vec![5],
            }],
            projects: vec![PickProject {
                id: 10,
                customer_id: 1,
                name: "Web".into(),
                billable_default: true,
                service_assignments: vec![],
            }],
            subprojects: vec![PickSubproject {
                id: 20,
                project_id: 10,
                name: "Sub".into(),
                billable_default: false,
                service_assignments: vec![],
            }],
            services: vec![
                PickService {
                    id: 5,
                    name: "Dev".into(),
                },
                PickService {
                    id: 6,
                    name: "Other".into(),
                },
            ],
        };
        let choice = |customer_id, project_id, subproject_id, service_id| Choice {
            customer_id,
            project_id,
            subproject_id,
            service_id,
            billable: true,
        };
        let mapped = named(&choice(1, Some(10), Some(20), 5), &pickers).unwrap();
        assert_eq!(mapped.customer, "Acme");
        assert_eq!(mapped.project.as_deref(), Some("Web"));
        assert_eq!(mapped.subproject.as_deref(), Some("Sub"));
        assert_eq!(mapped.service, "Dev");

        for (choice, needle) in [
            (choice(99, Some(10), None, 5), "customer"),
            (choice(1, Some(99), None, 5), "project"),
            (choice(1, Some(10), Some(99), 5), "subproject"),
            (choice(1, Some(10), None, 6), "service"),
        ] {
            let err = named(&choice, &pickers).unwrap_err();
            assert_eq!(err.kind, ErrorKind::StaleMapping);
            assert!(err.message.contains(needle), "{}", err.message);
        }
    }

    #[test]
    fn tracker_errors_for_keyring_and_store_map_to_internal() {
        let keyring = ApiError::from(TrackerError::Keyring("locked".into()));
        assert_eq!(keyring.kind, ErrorKind::Internal);
        let store = ApiError::from(TrackerError::Store(crate::store::StoreError::NotALocalRow(
            "row".into(),
        )));
        assert_eq!(store.kind, ErrorKind::Internal);
    }
}
