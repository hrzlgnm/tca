// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Time tracker commands (ADR 0007): connect, status and disconnect for
//! Clockodo, and booking Time entries from Events. The API key crosses IPC
//! once, as an input, and is never returned. Each connection change is
//! announced with `clockodoChanged`; a booking or edit attempt with
//! `timeEntriesChanged`.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State, async_runtime::spawn_blocking};
use tca_core::{
    clockodo::{Pickers, Refresh, TrackerError},
    contract::{
        self, AbsenceView, ApiError, ErrorKind, OccurrenceId, TimeCustomerColorView, events,
    },
    store::StoredTimeTracker,
    tracking::{
        self, AbsenceBooking, Booked, Booking, Choice, CustomerBookingPreference, EntryEdit,
        Suggestion,
    },
};

use crate::{
    accounts::{Accounts, Failure},
    sync::SharedSync,
};

/// The connected Time tracker as the UI sees it; never its API key.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeTrackerStatus {
    email: String,
    user_name: String,
    needs_login: bool,
    /// The edit lock's first editable day, when one is known (#126).
    edit_lock: Option<String>,
}

impl From<StoredTimeTracker> for TimeTrackerStatus {
    fn from(tracker: StoredTimeTracker) -> Self {
        let edit_lock = tca_core::store::effective_edit_lock_of(&tracker);
        Self {
            email: tracker.email,
            user_name: tracker.user_name,
            needs_login: tracker.needs_login,
            edit_lock,
        }
    }
}

impl From<TrackerError> for Failure {
    fn from(err: TrackerError) -> Self {
        let message = err.to_string();
        let kind = match err {
            TrackerError::NoKeyring => "noKeyring",
            TrackerError::InvalidEmail => "invalidEmail",
            TrackerError::WrongLogin => "wrongLogin",
            TrackerError::RateLimited => "rateLimited",
            TrackerError::NeedsLogin => "needsLogin",
            TrackerError::Refused(_)
            | TrackerError::AbsenceRefused { .. }
            | TrackerError::Stale(_) => "refused",
            TrackerError::NotFound(_) => "notFound",
            TrackerError::Unreachable(_) | TrackerError::Uncertain(_) | TrackerError::Server(_) => {
                "server"
            }
            TrackerError::Keyring(_) => "keyring",
            TrackerError::Store(_) => "store",
        };
        Failure::new(kind, message)
    }
}

type Shared<'a> = State<'a, Arc<Accounts>>;

async fn blocking<T: Send + 'static>(
    accounts: &Shared<'_>,
    work: impl FnOnce(&Accounts) -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    let accounts = Arc::clone(accounts);
    spawn_blocking(move || work(&accounts))
        .await
        .map_err(|err| Failure::new("internal", err.to_string()))?
}

#[tauri::command]
pub async fn get_clockodo_status(
    accounts: Shared<'_>,
) -> Result<Option<TimeTrackerStatus>, Failure> {
    blocking(&accounts, |a| {
        Ok(a.tracker.status(a.store()?)?.map(TimeTrackerStatus::from))
    })
    .await
}

/// Warms the picker cache in the background (#214) right after a connect,
/// so a booking dialog opened later reads the cache instead of fetching on
/// click. Best effort and off the caller's path: a failure leaves the
/// dialog's cold-cache fallback to fetch on open, except a refused key,
/// which `clockodoChanged` announces like a failed refresh.
pub(crate) fn warm_picker_cache(app: AppHandle, accounts: Arc<Accounts>) {
    warm_up(app, accounts, false);
}

/// The startup warm-up: reconciles the stored edit lock with Clockodo once
/// per start (#333), then warms the picker cache as [`warm_picker_cache`]
/// does. Both run in the background, off the UI path.
pub(crate) fn warm_up_on_startup(app: AppHandle, accounts: Arc<Accounts>) {
    warm_up(app, accounts, true);
}

fn warm_up(app: AppHandle, accounts: Arc<Accounts>, reconcile_edit_lock: bool) {
    tauri::async_runtime::spawn(async move {
        let _ = spawn_blocking(move || {
            let Ok(store) = accounts.store() else {
                return;
            };
            let connected = matches!(
                accounts.tracker.status(store),
                Ok(Some(tracker)) if !tracker.needs_login
            );
            if !connected {
                return;
            }
            if reconcile_edit_lock {
                // Best effort: a failed read keeps the stored lock and is
                // silent; only a real change or a refused key is announced.
                match accounts.tracker.refresh_edit_lock(store) {
                    Ok(Refresh::Changed) => {
                        let _ = app.emit(events::CLOCKODO_CHANGED, ());
                    }
                    Ok(Refresh::LoggedOut) => {
                        let _ = app.emit(events::CLOCKODO_CHANGED, ());
                        // A refused key fails the picker fetch too: ask once.
                        return;
                    }
                    Ok(Refresh::Unchanged | Refresh::Skipped) => {}
                    Err(err) => eprintln!(
                        "tca: Clockodo edit lock unavailable; keeping the stored one: {err}"
                    ),
                }
            }
            match accounts.tracker.prefetch_pickers(store) {
                Ok(()) => {}
                Err(TrackerError::NeedsLogin) => {
                    let _ = app.emit(events::CLOCKODO_CHANGED, ());
                }
                Err(err) => eprintln!(
                    "tca: Clockodo picker warm-up unavailable; dialogs will fetch on open: {err}"
                ),
            }
        })
        .await;
    });
}

/// Connects, or logs a tracker that needs login in again.
#[tauri::command]
pub async fn connect_clockodo(
    app: AppHandle,
    accounts: Shared<'_>,
    email: String,
    api_key: String,
) -> Result<TimeTrackerStatus, Failure> {
    let connected = blocking(&accounts, move |a| {
        Ok(a.tracker.connect(a.store()?, &email, &api_key)?)
    })
    .await?;
    let _ = app.emit(events::CLOCKODO_CHANGED, ());
    warm_picker_cache(app, Arc::clone(&accounts));
    Ok(connected.into())
}

#[tauri::command]
pub async fn disconnect_clockodo(app: AppHandle, accounts: Shared<'_>) -> Result<(), Failure> {
    blocking(&accounts, |a| Ok(a.tracker.disconnect(a.store()?)?)).await?;
    let _ = app.emit(events::CLOCKODO_CHANGED, ());
    Ok(())
}

/// Reads the shown range's Time entries from Clockodo into the cache; the
/// week view asks on open, on focus and every few minutes (decision #15).
/// `timeEntriesChanged` follows a change, `clockodoChanged` a refused key.
#[tauri::command]
pub async fn refresh_time_entries(
    app: AppHandle,
    accounts: Shared<'_>,
    sync: SharedSync<'_>,
    from_date: String,
    to_date: String,
    display_zone: String,
) -> Result<(), Failure> {
    // Only the range read counts as Time tracker activity: the picker
    // prefetch below is best effort and must not light the indicator.
    let sync = Arc::clone(sync.inner());
    let refreshed = blocking(&accounts, move |a| {
        let window = contract::range_window(&from_date, &to_date, &display_zone)
            .map_err(|err| Failure::new("validation", err.message))?;
        let store = a.store()?;
        let mut refreshed = {
            let _refreshing = sync.track_time_refresh();
            a.tracker.refresh(store, window.start, window.end)?
        };
        // The week view loading populates the picker cache (#127), so the
        // booking dialog preselects from it without fetching. Best effort:
        // a picker failure must not fail a refresh that already succeeded —
        // except a refused key, which the login marking already recorded:
        // report it as logged out so `clockodoChanged` follows.
        if !matches!(refreshed, Refresh::LoggedOut)
            && matches!(
                a.tracker.prefetch_pickers(store),
                Err(TrackerError::NeedsLogin)
            )
        {
            refreshed = Refresh::LoggedOut;
        }
        Ok(refreshed)
    })
    .await?;
    match refreshed {
        Refresh::Changed => {
            let _ = app.emit(events::TIME_ENTRIES_CHANGED, ());
        }
        Refresh::LoggedOut => {
            let _ = app.emit(events::CLOCKODO_CHANGED, ());
            let _ = app.emit(events::TIME_ENTRIES_CHANGED, ());
        }
        Refresh::Skipped | Refresh::Unchanged => {}
    }
    Ok(())
}

/// Runs blocking tracking work off the async runtime. A `needsLogin`
/// answer may have just marked the tracker, so it announces
/// `clockodoChanged`.
async fn tracking<T: Send + 'static>(
    app: &AppHandle,
    accounts: &Shared<'_>,
    work: impl FnOnce(&Accounts) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let accounts = Arc::clone(accounts);
    let result = spawn_blocking(move || work(&accounts))
        .await
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?;
    if let Err(err) = &result
        && err.kind == ErrorKind::NeedsLogin
    {
        let _ = app.emit(events::CLOCKODO_CHANGED, ());
    }
    result
}

fn store_of(a: &Accounts) -> Result<&std::sync::Mutex<tca_core::store::Store>, ApiError> {
    a.store()
        .map_err(|failure| ApiError::new(ErrorKind::Internal, failure.message))
}

/// The customers, projects, subprojects and services to book on, fresh
/// from Clockodo.
#[tauri::command]
pub async fn get_clockodo_pickers(
    app: AppHandle,
    accounts: Shared<'_>,
) -> Result<Pickers, ApiError> {
    tracking(&app, &accounts, |a| {
        tracking::pickers(&a.tracker, store_of(a)?)
    })
    .await
}

/// Picker lists for new bookings, excluding Customers hidden from them locally.
#[tauri::command]
pub async fn get_clockodo_booking_pickers(
    app: AppHandle,
    accounts: Shared<'_>,
) -> Result<Pickers, ApiError> {
    tracking(&app, &accounts, |a| {
        tracking::booking_pickers(&a.tracker, store_of(a)?)
    })
    .await
}

/// Saved local booking preferences for the connected Clockodo login.
#[tauri::command]
pub async fn get_customer_booking_preferences(
    app: AppHandle,
    accounts: Shared<'_>,
) -> Result<Vec<CustomerBookingPreference>, ApiError> {
    tracking(&app, &accounts, |a| {
        tracking::customer_booking_preferences(store_of(a)?)
    })
    .await
}

#[tauri::command]
pub async fn set_customer_booking_project_default(
    app: AppHandle,
    accounts: Shared<'_>,
    customer_id: i64,
    project_id: Option<i64>,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::set_customer_project_default(&a.tracker, store_of(a)?, customer_id, project_id)
    })
    .await
}

#[tauri::command]
pub async fn clear_customer_booking_project_default(
    app: AppHandle,
    accounts: Shared<'_>,
    customer_id: i64,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::clear_customer_project_default(store_of(a)?, customer_id)
    })
    .await
}

#[tauri::command]
pub async fn set_customer_booking_service_default(
    app: AppHandle,
    accounts: Shared<'_>,
    customer_id: i64,
    service_id: i64,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::set_customer_service_default(&a.tracker, store_of(a)?, customer_id, service_id)
    })
    .await
}

#[tauri::command]
pub async fn clear_customer_booking_service_default(
    app: AppHandle,
    accounts: Shared<'_>,
    customer_id: i64,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::clear_customer_service_default(store_of(a)?, customer_id)
    })
    .await
}

#[tauri::command]
pub async fn set_customer_hidden_from_picker(
    app: AppHandle,
    accounts: Shared<'_>,
    customer_id: i64,
    hidden_from_picker: bool,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::set_customer_hidden_from_picker(
            &a.tracker,
            store_of(a)?,
            customer_id,
            hidden_from_picker,
        )
    })
    .await
}

/// Customers whose Clockodo colors are cached for the connected login.
#[tauri::command]
pub async fn get_time_customer_colors(
    app: AppHandle,
    accounts: Shared<'_>,
) -> Result<Vec<TimeCustomerColorView>, ApiError> {
    tracking(&app, &accounts, |a| {
        contract::get_time_customer_colors(&store_of(a)?.lock().unwrap_or_else(|p| p.into_inner()))
    })
    .await
}

/// Sets or resets a local customer color override, then invalidates the lane.
#[tauri::command]
pub async fn set_time_customer_color(
    app: AppHandle,
    accounts: Shared<'_>,
    customer_id: i64,
    color_code: Option<i64>,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        contract::set_time_customer_color(
            &store_of(a)?.lock().unwrap_or_else(|p| p.into_inner()),
            customer_id,
            color_code,
        )
    })
    .await?;
    let _ = app.emit(events::TIME_ENTRIES_CHANGED, ());
    Ok(())
}

/// The connected login's Tracking mapping for an Occurrence's Leading
/// Category; none when the Occurrence is not Trackable (ADR 0020).
#[tauri::command]
pub async fn get_tracking_suggestion(
    app: AppHandle,
    accounts: Shared<'_>,
    occurrence_id: OccurrenceId,
) -> Result<Option<Suggestion>, ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::suggestion(
            &store_of(a)?.lock().unwrap_or_else(|p| p.into_inner()),
            &occurrence_id,
        )
    })
    .await
}

/// The most recent successful booking's Choice (#126), pre-filling
/// occurrence-free booking only. Local only: it answers with no tracker
/// connected, and `None` before the first booking.
#[tauri::command]
pub async fn get_last_used_choice(
    app: AppHandle,
    accounts: Shared<'_>,
) -> Result<Option<Choice>, ApiError> {
    tracking(&app, &accounts, |a| {
        tracking::last_used_choice(&store_of(a)?.lock().unwrap_or_else(|p| p.into_inner()))
    })
    .await
}

/// Books one Time entry from an Occurrence; awaited, never queued, since
/// Clockodo's POST is not idempotent. Without an Occurrence it books a
/// manual Time entry (#126).
#[tauri::command]
pub async fn book_tracking(
    app: AppHandle,
    accounts: Shared<'_>,
    booking: Booking,
) -> Result<Booked, ApiError> {
    let booked = tracking(&app, &accounts, move |a| {
        tracking::book(&a.tracker, store_of(a)?, &booking)
    })
    .await;
    // An uncertain outcome may already have adopted the entry into
    // the cache: the lane must hear about it even though booking did
    // not succeed (#126 review).
    if matches!(&booked, Err(err) if err.kind == ErrorKind::BookingUncertain) {
        let _ = app.emit(events::TIME_ENTRIES_CHANGED, ());
    }
    let booked = booked?;
    let _ = app.emit(events::TIME_ENTRIES_CHANGED, ());
    Ok(booked)
}

/// Replaces a Time entry's fields (#126 editing): awaited, with the
/// same lost-answer resync as booking. No Tracking mapping or last-used
/// choice is written.
#[tauri::command]
pub async fn update_time_entry(
    app: AppHandle,
    accounts: Shared<'_>,
    edit: EntryEdit,
) -> Result<Booked, ApiError> {
    let edited = tracking(&app, &accounts, move |a| {
        tracking::update_time_entry(&a.tracker, store_of(a)?, &edit)
    })
    .await;
    // A stale refusal may reconcile the cache before returning an error.
    let _ = app.emit(events::TIME_ENTRIES_CHANGED, ());
    edited
}

/// Books one Absence for the signed-in login (#128): awaited, never
/// queued, since Clockodo's POST is not idempotent. The tracker
/// assigns the approval status; tca sends none. The tracking event
/// invalidates the lane, which re-pulls its Absences with its entries.
#[tauri::command]
pub async fn book_absence(
    app: AppHandle,
    accounts: Shared<'_>,
    booking: AbsenceBooking,
) -> Result<AbsenceView, ApiError> {
    let booked = tracking(&app, &accounts, move |a| {
        tracking::book_absence(&a.tracker, store_of(a)?, &booking)
    })
    .await;
    // An uncertain outcome may already have adopted the Absence into
    // the cache: the lane must hear about it even though booking did
    // not succeed, as with Time entries.
    if matches!(&booked, Err(err) if err.kind == ErrorKind::BookingUncertain) {
        let _ = app.emit(events::TIME_ENTRIES_CHANGED, ());
    }
    let booked = booked?;
    let _ = app.emit(events::TIME_ENTRIES_CHANGED, ());
    Ok(booked)
}

/// Deletes a Time entry the user is editing (#126); multi-day and
/// edit-locked entries refuse here, core-side.
#[tauri::command]
pub async fn delete_time_entry(
    app: AppHandle,
    accounts: Shared<'_>,
    entry_id: i64,
    zone: String,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::delete_time_entry(&a.tracker, store_of(a)?, entry_id, &zone)
    })
    .await?;
    let _ = app.emit(events::TIME_ENTRIES_CHANGED, ());
    Ok(())
}
