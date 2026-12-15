// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Time tracker commands (ADR 0007): connect, status and disconnect for
//! Clockodo. The API key crosses IPC once, as an input, and is never
//! returned. Each change is announced with `clockodoChanged`.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State, async_runtime::spawn_blocking};
use tca_core::{
    clockodo::{Refresh, TrackerError},
    contract::{self, events},
    store::StoredTimeTracker,
};

use crate::accounts::{Accounts, Failure};

/// The connected Time tracker as the UI sees it; never its API key.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeTrackerStatus {
    email: String,
    user_name: String,
    needs_login: bool,
}

impl From<StoredTimeTracker> for TimeTrackerStatus {
    fn from(tracker: StoredTimeTracker) -> Self {
        Self {
            email: tracker.email,
            user_name: tracker.user_name,
            needs_login: tracker.needs_login,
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
            TrackerError::Server(_) => "server",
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
    from_date: String,
    to_date: String,
    display_zone: String,
) -> Result<(), Failure> {
    let refreshed = blocking(&accounts, move |a| {
        let window = contract::range_window(&from_date, &to_date, &display_zone)
            .map_err(|err| Failure::new("validation", err.message))?;
        Ok(a.tracker.refresh(a.store()?, window.start, window.end)?)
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
