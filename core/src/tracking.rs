// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Booking Time entries from Events, and undoing them (decisions #17, #18,
//! #26, #27). Unlike Calendar edits these are awaited remote calls, not
//! Pending changes, because Clockodo's POST is not idempotent (ADR 0007).
//! Tracking mappings and the Occurrence → Time entry links live in the
//! local store only.

use std::sync::{Mutex, MutexGuard};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{
    clockodo::{NewEntry, Pickers, TimeTracker, TrackerError},
    contract::{self, ApiError, ErrorKind, OccurrenceId, TimeEntrySnapshot, TimeEntryView},
    store::{
        CalendarId, MappingKey, Store, StoredCustomerBookingPreference, StoredMapping,
        StoredTimeEntry, TrackedOccurrence,
    },
};

/// What to book on: the ids a Tracking mapping stores.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub customer_id: i64,
    pub project_id: Option<i64>,
    pub subproject_id: Option<i64>,
    pub service_id: i64,
    /// Asked for; Clockodo may decide otherwise.
    pub billable: bool,
}

/// One booking from the tracking dialog. Without an Occurrence (#126)
/// it is a manual Time entry: same fields, no Event link, no Tracking
/// mapping read or written.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Booking {
    pub occurrence_id: Option<OccurrenceId>,
    pub choice: Choice,
    /// RFC 3339 instants; the Event's own times unless edited.
    pub start: String,
    pub end: String,
    /// The entry's description; the Event title unless edited, empty
    /// for a manual booking.
    pub text: String,
    /// The Display zone (`tzdata` name): day boundaries for the lock
    /// and single-day checks are the user's days, not UTC's (#126 review).
    #[serde(default = "utc_zone")]
    pub zone: String,
}

fn utc_zone() -> String {
    "UTC".to_owned()
}

/// One edit to a booked Time entry (#126): the entry's id and its new
/// fields. Carries no Occurrence — an edit never writes a link, a
/// Tracking mapping or the last-used choice.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryEdit {
    pub entry_id: i64,
    /// The exact entry snapshot the user opened or the previous Undo step wrote.
    pub expected: TimeEntrySnapshot,
    pub choice: Choice,
    /// RFC 3339 instants on one day.
    pub start: String,
    pub end: String,
    pub text: String,
    /// The Display zone: day boundaries are the user's days (#126 review).
    #[serde(default = "utc_zone")]
    pub zone: String,
}

/// [`book`]'s answer: the Time entry as Clockodo stored it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Booked {
    pub entry: TimeEntryView,
    pub occurrence_id: Option<OccurrenceId>,
    /// Booking it stopped the user's running clock; Undo won't restart it.
    pub stopped_clock: bool,
}

/// [`undo`]'s answer: the Occurrence that is no longer tracked, if the
/// entry was booked from one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Undone {
    pub occurrence_id: Option<OccurrenceId>,
}

/// Where a suggestion came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Via {
    Series,
    Title,
}

/// The stored Tracking mapping for an Event, with its names as of the
/// booking that stored it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub choice: Choice,
    pub customer: String,
    pub project: Option<String>,
    pub subproject: Option<String>,
    pub service: String,
    pub via: Via,
}

/// Locally configured customer defaults and booking visibility.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomerBookingPreference {
    pub customer_id: i64,
    pub customer: String,
    pub project_default_set: bool,
    pub project_id: Option<i64>,
    pub project: Option<String>,
    pub service_id: Option<i64>,
    pub service: Option<String>,
    pub disabled: bool,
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
            disabled: preference.disabled,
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
    Ok(tracker.pickers(store)?)
}

/// The picker lists available to new bookings, excluding locally disabled
/// Customers. Settings use [`pickers`] so disabled Customers remain manageable.
pub fn booking_pickers(tracker: &TimeTracker, store: &Mutex<Store>) -> Result<Pickers, ApiError> {
    let snapshot = lock(store)
        .time_tracker()?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?;
    let mut pickers = tracker.pickers(store)?;
    let store = lock(store);
    ensure_same_tracker(&store, &snapshot)?;
    let disabled: std::collections::HashSet<_> = store
        .time_customer_booking_preferences(snapshot.user_id)?
        .into_iter()
        .filter_map(|preference| preference.disabled.then_some(preference.customer_id))
        .collect();
    pickers
        .customers
        .retain(|customer| !disabled.contains(&customer.id));
    pickers
        .projects
        .retain(|project| !disabled.contains(&project.customer_id));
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
    let generation = tracker.connection_generation();
    let (snapshot, pickers) = fresh_preference_pickers(tracker, store)?;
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
    ensure_same_tracker_generation(&store, &snapshot, tracker, generation)?;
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
    let generation = tracker.connection_generation();
    let (snapshot, pickers) = fresh_preference_pickers(tracker, store)?;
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
    ensure_same_tracker_generation(&store, &snapshot, tracker, generation)?;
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

pub fn set_customer_booking_disabled(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    customer_id: i64,
    disabled: bool,
) -> Result<(), ApiError> {
    let generation = tracker.connection_generation();
    let (snapshot, existing) = {
        let store = lock(store);
        let snapshot = store
            .time_tracker()?
            .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?;
        let existing = store.time_customer_booking_preference(snapshot.user_id, customer_id)?;
        (snapshot, existing)
    };
    if let Some(existing) = existing {
        let store = lock(store);
        ensure_same_tracker_generation(&store, &snapshot, tracker, generation)?;
        store.set_time_customer_booking_disabled(
            snapshot.user_id,
            customer_id,
            &existing.customer,
            disabled,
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
    ensure_same_tracker_generation(&store, &snapshot, tracker, generation)?;
    store.set_time_customer_booking_disabled(
        snapshot.user_id,
        customer_id,
        &customer.name,
        disabled,
    )?;
    Ok(())
}

fn fresh_preference_pickers(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
) -> Result<(crate::store::StoredTimeTracker, Pickers), ApiError> {
    let snapshot = lock(store)
        .time_tracker()?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?;
    let pickers = tracker.fresh_pickers(store)?;
    Ok((snapshot, pickers))
}

fn ensure_same_tracker_generation(
    store: &Store,
    snapshot: &crate::store::StoredTimeTracker,
    tracker: &TimeTracker,
    generation: u64,
) -> Result<(), ApiError> {
    ensure_same_tracker(store, snapshot)?;
    if tracker.connection_generation() != generation {
        return Err(ApiError::new(
            ErrorKind::Validation,
            "Clockodo was reconnected while saving; reload the settings and try again",
        ));
    }
    Ok(())
}

fn ensure_same_tracker(
    store: &Store,
    snapshot: &crate::store::StoredTimeTracker,
) -> Result<(), ApiError> {
    if store.time_tracker()?.as_ref() != Some(snapshot) {
        return Err(ApiError::new(
            ErrorKind::NeedsLogin,
            "the connected Time tracker changed; reload settings and try again",
        ));
    }
    Ok(())
}

/// The Tracking mapping to pre-fill the dialog with: the Series' first,
/// then the exact title's.
pub fn suggestion(store: &Store, id: &OccurrenceId) -> Result<Option<Suggestion>, ApiError> {
    let local = contract::find_event(store, id)?;
    let series = local.event.is_series().then(|| {
        (
            MappingKey::Series(local.event.uid().to_owned()),
            Via::Series,
        )
    });
    let title = local
        .event
        .summary()
        .filter(|title| !title.is_empty())
        .map(|title| (MappingKey::Title(title), Via::Title));
    for (key, via) in series.into_iter().chain(title) {
        if let Some(mapping) = store.tracking_mapping(&key)? {
            return Ok(Some(Suggestion {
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
                via,
            }));
        }
    }
    Ok(None)
}

/// The Choice of the most recent successful booking — manual or from an
/// Event — pre-filling occurrence-free booking only (#126). Stale ids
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

/// Books one Time entry, once: from an Occurrence, or manually without
/// one (#126). A booked Occurrence is refused (`doubleBooking`), and so
/// is a choice Clockodo no longer offers (`staleMapping`). On success
/// the entry joins the lane; from an Event it is linked to the
/// Occurrence and the choice becomes its Tracking mapping, while a
/// manual entry links to nothing and writes no mapping. Either way the
/// choice becomes the last-used Choice.
pub fn book(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    booking: &Booking,
) -> Result<Booked, ApiError> {
    book_with_disabled_customer(tracker, store, booking, false)
}

/// Recreates an entry the user deleted. Undo may restore a Customer that
/// was disabled after the original entry was booked.
pub fn restore_deleted_time_entry(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    booking: &Booking,
) -> Result<Booked, ApiError> {
    book_with_disabled_customer(tracker, store, booking, true)
}

fn book_with_disabled_customer(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    booking: &Booking,
    allow_disabled_customer: bool,
) -> Result<Booked, ApiError> {
    let _one_at_a_time = lock(&tracker.refreshing);
    // An Event holds the booking together: its link, the double-booking
    // guard and the Tracking mapping keys. Without one (#126) none of
    // them apply — the entry simply joins the lane unlinked.
    let (occurrence, keys) = match &booking.occurrence_id {
        Some(id) => {
            let occurrence = TrackedOccurrence {
                calendar: CalendarId::from_raw(id.calendar_id),
                uid: id.uid.clone(),
                recurrence_id: id.recurrence_id.clone().unwrap_or_default(),
            };
            let store = lock(store);
            let local = contract::find_event(&store, id)?;
            if store
                .tracked_occurrences()?
                .iter()
                .any(|(tracked, _)| *tracked == occurrence)
            {
                return Err(ApiError::new(
                    ErrorKind::DoubleBooking,
                    "this Event is already tracked",
                ));
            }
            let mut keys = Vec::new();
            if local.event.is_series() {
                keys.push(MappingKey::Series(local.event.uid().to_owned()));
            }
            if let Some(title) = local.event.summary().filter(|title| !title.is_empty()) {
                keys.push(MappingKey::Title(title));
            }
            (Some(occurrence), keys)
        }
        None => (None, Vec::new()),
    };
    let (since, until) = span_of(&booking.start, &booking.end)?;
    // A manual Time entry is single-day: never created into a span of
    // a day or more (#126). An Event's own overnight span books as it
    // always has.
    if booking.occurrence_id.is_none()
        && spans_days(since.as_second(), until.as_second(), &booking.zone)
    {
        return Err(ApiError::validation(
            "a Time entry cannot span more than a day",
        ));
    }
    // A manual Time entry is single-day: never created into a span of
    // a day or more (#126 review). An Event's overnight span books as
    // it always has.
    if booking.occurrence_id.is_none() && (until - since).as_secs() >= 86_400 {
        return Err(ApiError::validation(
            "a Time entry cannot span more than a day",
        ));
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
    ensure_same_tracker(&lock(store), &picker_tracker)?;
    ensure_customer_enabled(store, booking.choice.customer_id, allow_disabled_customer)?;
    let mapping = named(&booking.choice, &pickers)?;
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
        if store.time_tracker()?.map(|now| now.user_id) != Some(booked_as) {
            return Err(ApiError::validation(
                "Clockodo was reconnected while booking: the entry went to the previous login; \
                 check its Time entries in Clockodo",
            ));
        }
        store.record_booking(&entry, occurrence.as_ref(), &keys, &mapping)
    };
    if recorded.is_err() {
        // Reconnected meanwhile: adopt and the retry would run under
        // the new login and cache the old user's entry there — surface
        // the uncertain outcome instead, naming the created entry.
        if lock(store).time_tracker()?.map(|now| now.user_id) != Some(booked_as) {
            return Err(ApiError::new(
                ErrorKind::BookingUncertain,
                format!(
                    "Clockodo created entry #{} but the account changed before it could be \
                     recorded locally; refresh the lane instead of booking again",
                    created.id
                ),
            ));
        }
        // Clockodo confirmed the entry but the local write failed:
        // resync the span into the cache and record once more — never
        // surface a retryable failure that invites a duplicate POST.
        let widen = jiff::SignedDuration::from_hours(24);
        let from = since.checked_sub(widen).unwrap_or(Timestamp::MIN);
        let to = until.checked_add(widen).unwrap_or(Timestamp::MAX);
        let _ = tracker.adopt(store, from, to);
        lock(store)
            .record_booking(&entry, occurrence.as_ref(), &keys, &mapping)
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
    let color = lock(store).effective_time_customer_color(entry.customer_id)?;
    Ok(Booked {
        entry: contract::time_entry_view(entry, i64::MIN..i64::MAX, color)?,
        occurrence_id: booking.occurrence_id.clone(),
        stopped_clock: created.stopped_clock,
    })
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
    if spans_days(entry.since, entry.until, zone) {
        return Err(ApiError::validation(
            "multi-day Time entries cannot be edited or deleted in tca",
        ));
    }
    if before_lock(&day_in(entry.since, zone), edit_lock) {
        return Err(ApiError::validation(format!(
            "this entry is before the edit lock ({})",
            edit_lock.unwrap_or_default()
        )));
    }
    // No id check: an entry cached before its ids were stored carries
    // none, but an edit supplies a fresh choice and a delete needs
    // only the id — refusing either would strand such rows forever.
    Ok(())
}

/// A store-tracked Occurrence in contract terms.
fn occurrence_id_of(occurrence: TrackedOccurrence) -> OccurrenceId {
    OccurrenceId {
        calendar_id: occurrence.calendar.raw(),
        uid: occurrence.uid,
        recurrence_id: Some(occurrence.recurrence_id).filter(|rid| !rid.is_empty()),
    }
}

/// The Occurrence tracked into `entry_id`, in contract terms.
fn occurrence_of(store: &Store, entry_id: i64) -> Result<Option<OccurrenceId>, ApiError> {
    Ok(store
        .tracked_occurrences()?
        .into_iter()
        .find(|(_, tracked)| *tracked == entry_id)
        .map(|(occurrence, _)| occurrence_id_of(occurrence)))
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
/// Occurrence link, Tracking mapping or last-used choice is written —
/// editing is not booking. Undo is the caller writing the prior
/// fields back through here.
pub fn update_time_entry(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    edit: &EntryEdit,
) -> Result<Booked, ApiError> {
    update_time_entry_with_disabled_customer(tracker, store, edit, false)
}

/// Restores an edit through Undo, which may return to a Customer disabled
/// after the entry was originally booked.
pub fn restore_time_entry(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    edit: &EntryEdit,
) -> Result<Booked, ApiError> {
    update_time_entry_with_disabled_customer(tracker, store, edit, true)
}

fn update_time_entry_with_disabled_customer(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    edit: &EntryEdit,
    allow_disabled_customer: bool,
) -> Result<Booked, ApiError> {
    let _one_at_a_time = lock(&tracker.refreshing);
    let (since, until) = span_of(&edit.start, &edit.end)?;
    // The single-day invariant binds the new span, not only the entry
    // being edited: an edit never creates a multi-day entry (#126).
    if spans_days(since.as_second(), until.as_second(), &edit.zone) {
        return Err(ApiError::validation(
            "a Time entry cannot span more than a day",
        ));
    }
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
    let user = lock(store).time_tracker()?.map(|now| now.user_id);
    let pickers = tracker.fresh_pickers(store)?;
    if lock(store).time_tracker()?.map(|now| now.user_id) != user {
        return Err(ApiError::validation(
            "Clockodo was reconnected while saving: pick the entry up again",
        ));
    }
    ensure_customer_enabled(
        store,
        edit.choice.customer_id,
        allow_disabled_customer || current.customer_id == Some(edit.choice.customer_id),
    )?;
    let mapping = match named(&edit.choice, &pickers) {
        Ok(mapping) => mapping,
        // Undoing an edit replays the saved choice: if Clockodo has
        // since archived its project or service, the entry's own
        // current ids and names are the only honest fallback — the
        // edit being undone changed fields, not identity (#126 review).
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
    // The user the PUT actually went out as, returned by the tracker:
    // captured here after the fact it could name a reconnected login
    // that never sent anything (#126 round-3 review).
    let (created, user) = tracker.update(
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
    if store.time_tracker()?.map(|now| now.user_id) != Some(user) {
        return Err(ApiError::validation(
            "Clockodo was reconnected while saving: the change went to the previous login; \
             check its Time entries in Clockodo",
        ));
    }
    store.record_update(&entry)?;
    let occurrence_id = occurrence_of(&store, edit.entry_id)?;
    let color = store.effective_time_customer_color(entry.customer_id)?;
    Ok(Booked {
        entry: contract::time_entry_view(entry, i64::MIN..i64::MAX, color)?,
        occurrence_id,
        stopped_clock: false,
    })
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
/// (#126): the guarded counterpart of [`undo`], which retracts a
/// just-booked Time entry. Multi-day and locked entries refuse here as
/// they do edits; deleting removes any Event's tracked marker.
pub fn delete_time_entry(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    entry_id: i64,
    zone: &str,
) -> Result<Undone, ApiError> {
    let _one_at_a_time = lock(&tracker.refreshing);
    let current = cached(store, entry_id)?
        .ok_or_else(|| ApiError::validation("this Time entry is not in the lane"))?;
    let edit_lock = lock(store).edit_lock()?;
    editable(&current, edit_lock.as_deref(), zone)?;
    // The DELETE reconciles its own lost answer under its login;
    // `user` here is only the reconnect check below's baseline.
    let user = match tracker.delete(store, entry_id) {
        Ok((_, sent_as)) => Some(sent_as),
        Err(err) => return Err(err.into()),
    };
    // Reconnected as someone else while the DELETE was in flight: this
    // cache is a different account's and keeps its own rows.
    let mut store = lock(store);
    if store.time_tracker()?.map(|now| now.user_id) != user {
        return Err(ApiError::validation(
            "Clockodo was reconnected while deleting: the entry was deleted from the previous login; \
             check its Time entries in Clockodo",
        ));
    }
    let occurrence = store.remove_time_entry(entry_id)?;
    Ok(Undone {
        occurrence_id: occurrence.map(occurrence_id_of),
    })
}

/// Deletes the Time entry `entry_id` in Clockodo and from the lane; the
/// Occurrence booked into it is no longer tracked. A refusal (an edit
/// lock, a billed entry) comes back with Clockodo's message.
pub fn undo(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    entry_id: i64,
) -> Result<Undone, ApiError> {
    // An older refresh must not put the deleted entry back.
    let _one_at_a_time = lock(&tracker.refreshing);
    tracker.delete(store, entry_id)?;
    let occurrence = lock(store).remove_time_entry(entry_id)?;
    Ok(Undone {
        occurrence_id: occurrence.map(occurrence_id_of),
    })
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

fn ensure_customer_enabled(
    store: &Mutex<Store>,
    customer_id: i64,
    allow_existing_disabled: bool,
) -> Result<(), ApiError> {
    let store = lock(store);
    let tracker = store
        .time_tracker()?
        .ok_or_else(|| ApiError::new(ErrorKind::NeedsLogin, "no Time tracker is connected"))?;
    let disabled = store
        .time_customer_booking_preference(tracker.user_id, customer_id)?
        .is_some_and(|preference| preference.disabled);
    if disabled && !allow_existing_disabled {
        return Err(ApiError::new(
            ErrorKind::StaleMapping,
            "this Customer is disabled in tca; re-enable it in Time tracker settings or choose another Customer",
        ));
    }
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
