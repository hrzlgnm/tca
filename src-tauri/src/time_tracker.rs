// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Time tracker commands (ADR 0007): connect, status and disconnect for
//! Clockodo, and booking Time entries from Events. The API key crosses IPC
//! once, as an input, and is never returned. Each connection change is
//! announced with `clockodoChanged`; a booking or edit attempt with
//! `timeEntriesChanged`.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, State, async_runtime::spawn_blocking};
use tauri_specta::Event;
use tca_core::{
    api::{self, ApiError, ErrorKind},
    logging::{Category, Field, Level, Operation, Record},
    mutex::lock,
    tracking::{
        self, AbsenceBooking, Booked, Booking, Choice, CustomerBookingPreference, EntryEdit,
        Suggestion,
        clockodo::{Pickers, Refresh, TrackerError},
        store::StoredTimeTracker,
        views::{
            self, AbsenceView, TimeCustomerColorView, TimeTrackingRangeQuery, TimeTrackingRangeView,
        },
    },
};

use crate::{
    accounts::Accounts,
    bindings::events::{ClockodoChangedEvent, TimeEntriesChangedEvent, UndoStateChangedEvent},
    sync::SharedSync,
};

/// The connected Time tracker as the UI sees it; never its API key.
#[derive(specta::Type, Serialize)]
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
        let edit_lock = tracking::store::effective_edit_lock_of(&tracker);
        Self {
            email: tracker.email,
            user_name: tracker.user_name,
            needs_login: tracker.needs_login,
            edit_lock,
        }
    }
}

type Shared<'a> = State<'a, Arc<Accounts>>;

async fn blocking<T: Send + 'static>(
    accounts: &Shared<'_>,
    work: impl FnOnce(&Accounts) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let accounts = Arc::clone(accounts);
    spawn_blocking(move || work(&accounts))
        .await
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
}

#[tauri::command]
pub async fn get_clockodo_status(
    accounts: Shared<'_>,
) -> Result<Option<TimeTrackerStatus>, ApiError> {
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
pub(crate) fn warm_picker_cache<R: tauri::Runtime>(app: AppHandle<R>, accounts: Arc<Accounts>) {
    warm_up(app, accounts, false);
}

/// The startup warm-up: reconciles the stored edit lock with Clockodo once
/// per start (#333), then warms the picker cache as [`warm_picker_cache`]
/// does. Both run in the background, off the UI path.
pub(crate) fn warm_up_on_startup<R: tauri::Runtime>(app: AppHandle<R>, accounts: Arc<Accounts>) {
    warm_up(app, accounts, true);
}

fn warm_up<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Arc<Accounts>,
    reconcile_edit_lock: bool,
) {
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
                        let _ = ClockodoChangedEvent.emit(&app);
                    }
                    Ok(Refresh::LoggedOut) => {
                        let _ = ClockodoChangedEvent.emit(&app);
                        // A refused key fails the picker fetch too: ask once.
                        return;
                    }
                    Ok(Refresh::Unchanged | Refresh::Skipped) => {}
                    Err(err) => {
                        Record::new(Level::Warn, Category::Tracking, Operation::new("edit_lock"))
                            .with_error(&err)
                            .emit()
                    }
                }
            }
            match accounts.tracker.prefetch_pickers(store) {
                Ok(()) => {}
                Err(TrackerError::NeedsLogin) => {
                    let _ = ClockodoChangedEvent.emit(&app);
                }
                Err(err) => Record::new(Level::Warn, Category::Tracking, Operation::new("pickers"))
                    .with_error(&err)
                    .field(Field::Kind("warm_up"))
                    .emit(),
            }
        })
        .await;
    });
}

/// Connects, or logs a tracker that needs login in again.
#[tauri::command]
pub async fn connect_clockodo<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    email: String,
    api_key: String,
) -> Result<TimeTrackerStatus, ApiError> {
    let connected = blocking(&accounts, move |a| {
        Ok(a.tracker.connect(a.store()?, &email, &api_key)?)
    })
    .await?;
    let _ = ClockodoChangedEvent.emit(&app);
    warm_picker_cache(app, Arc::clone(&accounts));
    Ok(connected.into())
}

#[tauri::command]
pub async fn disconnect_clockodo<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
) -> Result<(), ApiError> {
    blocking(&accounts, |a| Ok(a.tracker.disconnect(a.store()?)?)).await?;
    let _ = ClockodoChangedEvent.emit(&app);
    Ok(())
}

/// Reads the shown range's Time entries from Clockodo into the cache; the
/// week view asks on open, on focus and every few minutes (decision #15).
/// `timeEntriesChanged` follows a change, `clockodoChanged` a refused key.
#[tauri::command]
pub async fn refresh_time_entries<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    sync: SharedSync<'_, R>,
    from_date: String,
    to_date: String,
    display_zone: String,
) -> Result<(), ApiError> {
    // Only the range read counts as Time tracker activity: the picker
    // prefetch below is best effort and must not light the indicator.
    let sync = Arc::clone(sync.inner());
    let refreshed = blocking(&accounts, move |a| {
        let window = api::range_window(&from_date, &to_date, &display_zone)
            .map_err(|err| ApiError::validation(err.message))?;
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
            let _ = TimeEntriesChangedEvent.emit(&app);
        }
        Refresh::LoggedOut => {
            let _ = ClockodoChangedEvent.emit(&app);
            let _ = TimeEntriesChangedEvent.emit(&app);
        }
        Refresh::Skipped | Refresh::Unchanged => {}
    }
    Ok(())
}

/// Tells the lane that its entries moved, and what Undo reaches now.
fn entries_changed<R: tauri::Runtime>(app: &AppHandle<R>) {
    let _ = TimeEntriesChangedEvent.emit(app);
    let _ = UndoStateChangedEvent.emit(app);
}

/// Runs blocking tracking work off the async runtime. A `needsLogin`
/// answer may have just marked the tracker, so it announces
/// `clockodoChanged`.
pub(crate) async fn tracking<R: tauri::Runtime, T: Send + 'static>(
    app: &AppHandle<R>,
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
        let _ = ClockodoChangedEvent.emit(app);
    }
    result
}

/// The cached Time entries and Absences of a range.
#[tauri::command]
pub async fn get_time_tracking_range<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    query: TimeTrackingRangeQuery,
) -> Result<TimeTrackingRangeView, ApiError> {
    tracking(&app, &accounts, move |a| {
        views::get_time_tracking_range(&lock(a.store()?), &query)
    })
    .await
}

/// The customers, projects, subprojects and services to book on, fresh
/// from Clockodo.
#[tauri::command]
pub async fn get_clockodo_pickers<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
) -> Result<Pickers, ApiError> {
    tracking(&app, &accounts, |a| {
        tracking::pickers(&a.tracker, a.store()?)
    })
    .await
}

/// Picker lists for new bookings, excluding Customers hidden from them locally.
#[tauri::command]
pub async fn get_clockodo_booking_pickers<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
) -> Result<Pickers, ApiError> {
    tracking(&app, &accounts, |a| {
        tracking::booking_pickers(&a.tracker, a.store()?)
    })
    .await
}

/// Saved local booking preferences for the connected Clockodo login.
#[tauri::command]
pub async fn get_customer_booking_preferences<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
) -> Result<Vec<CustomerBookingPreference>, ApiError> {
    tracking(&app, &accounts, |a| {
        tracking::customer_booking_preferences(a.store()?)
    })
    .await
}

#[tauri::command]
pub async fn set_customer_booking_project_default<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    customer_id: i64,
    project_id: Option<i64>,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::set_customer_project_default(&a.tracker, a.store()?, customer_id, project_id)
    })
    .await
}

#[tauri::command]
pub async fn clear_customer_booking_project_default<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    customer_id: i64,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::clear_customer_project_default(a.store()?, customer_id)
    })
    .await
}

#[tauri::command]
pub async fn set_customer_booking_service_default<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    customer_id: i64,
    service_id: i64,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::set_customer_service_default(&a.tracker, a.store()?, customer_id, service_id)
    })
    .await
}

#[tauri::command]
pub async fn clear_customer_booking_service_default<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    customer_id: i64,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::clear_customer_service_default(a.store()?, customer_id)
    })
    .await
}

#[tauri::command]
pub async fn set_customer_hidden_from_picker<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    customer_id: i64,
    hidden_from_picker: bool,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::set_customer_hidden_from_picker(
            &a.tracker,
            a.store()?,
            customer_id,
            hidden_from_picker,
        )
    })
    .await
}

/// Customers whose Clockodo colors are cached for the connected login.
#[tauri::command]
pub async fn get_time_customer_colors<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
) -> Result<Vec<TimeCustomerColorView>, ApiError> {
    tracking(&app, &accounts, |a| {
        views::get_time_customer_colors(&lock(a.store()?))
    })
    .await
}

/// Sets or resets a local customer color override, then invalidates the lane.
#[tauri::command]
pub async fn set_time_customer_color<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    customer_id: i64,
    color_code: Option<i64>,
) -> Result<(), ApiError> {
    tracking(&app, &accounts, move |a| {
        views::set_time_customer_color(&lock(a.store()?), customer_id, color_code)
    })
    .await?;
    let _ = TimeEntriesChangedEvent.emit(&app);
    Ok(())
}

/// The connected login's Tracking mapping for an Event's Leading
/// Category (ADR 0020).
#[tauri::command]
pub async fn get_tracking_suggestion<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    category: String,
) -> Result<Option<Suggestion>, ApiError> {
    tracking(&app, &accounts, move |a| {
        tracking::suggestion(&lock(a.store()?), &category)
    })
    .await
}

/// The most recent successful booking's Choice (#126), pre-filling
/// occurrence-free booking only. Local only: it answers with no tracker
/// connected, and `None` before the first booking.
#[tauri::command]
pub async fn get_last_used_choice<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
) -> Result<Option<Choice>, ApiError> {
    tracking(&app, &accounts, |a| {
        tracking::last_used_choice(&lock(a.store()?))
    })
    .await
}

/// Books one Time entry from an Occurrence; awaited, never queued, since
/// Clockodo's POST is not idempotent. Without an Occurrence it books a
/// manual Time entry (#126).
#[tauri::command]
pub async fn book_tracking<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    booking: Booking,
) -> Result<Booked, ApiError> {
    let booked = tracking(&app, &accounts, move |a| {
        tracking::book(&a.tracker, a.store()?, &booking)
    })
    .await;
    // An uncertain outcome may already have adopted the entry into
    // the cache: the lane must hear about it even though booking did
    // not succeed (#126 review).
    if matches!(&booked, Err(err) if err.kind == ErrorKind::BookingUncertain) {
        entries_changed(&app);
    }
    let booked = booked?;
    entries_changed(&app);
    Ok(booked)
}

/// Replaces a Time entry's fields (#126 editing): awaited, with the
/// same lost-answer resync as booking. No Tracking mapping or last-used
/// choice is written.
#[tauri::command]
pub async fn update_time_entry<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    edit: EntryEdit,
) -> Result<Booked, ApiError> {
    let edited = tracking(&app, &accounts, move |a| {
        tracking::update_time_entry(&a.tracker, a.store()?, &edit)
    })
    .await;
    // A stale refusal may reconcile the cache before returning an error.
    entries_changed(&app);
    edited
}

/// Books one Absence for the signed-in login (#128): awaited, never
/// queued, since Clockodo's POST is not idempotent. The tracker
/// assigns the approval status; tca sends none. The tracking event
/// invalidates the lane, which re-pulls its Absences with its entries.
#[tauri::command]
pub async fn book_absence<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    booking: AbsenceBooking,
) -> Result<AbsenceView, ApiError> {
    let booked = tracking(&app, &accounts, move |a| {
        tracking::book_absence(&a.tracker, a.store()?, &booking)
    })
    .await;
    // An uncertain outcome may already have adopted the Absence into
    // the cache: the lane must hear about it even though booking did
    // not succeed, as with Time entries.
    if matches!(&booked, Err(err) if err.kind == ErrorKind::BookingUncertain) {
        entries_changed(&app);
    }
    let booked = booked?;
    entries_changed(&app);
    Ok(booked)
}

/// Deletes a Time entry the user is editing (#126); multi-day and
/// edit-locked entries refuse here, core-side.
#[tauri::command]
pub async fn delete_time_entry<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    entry_id: i64,
    zone: String,
) -> Result<Option<u32>, ApiError> {
    let deleted = tracking(&app, &accounts, move |a| {
        tracking::delete_time_entry(&a.tracker, a.store()?, entry_id, &zone)
    })
    .await;
    // One whose answer was lost is in the history too.
    entries_changed(&app);
    deleted
}
