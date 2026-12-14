// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Calendar commands (ADR 0007): thin wrappers over `tca_core::contract`.
//! Reads answer with joined data; mutations are applied by the core and
//! then announced as events, so every open view re-pulls.

use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
};

use jiff::Timestamp;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State, async_runtime::spawn_blocking};
use tca_core::{
    account::AccountSync,
    contract::{
        self, ApiError, CalendarChanged, CalendarView, ErrorKind, MutationResult, OccurrenceDetail,
        OccurrenceId, PendingChangeView, RangeQuery, RangeView, Scope, SyncStatus, events,
    },
    store::Store,
    sync::Sync,
};

use crate::accounts::Accounts;

type Shared<'a> = State<'a, Arc<Accounts>>;

/// Runs blocking store work off the async runtime, with the store locked.
async fn with_store<T: Send + 'static>(
    accounts: &Shared<'_>,
    work: impl FnOnce(&mut Store) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let accounts = Arc::clone(accounts);
    spawn_blocking(move || {
        let store = accounts
            .store
            .as_ref()
            .map_err(|message| ApiError::new(ErrorKind::Internal, message.clone()))?;
        work(&mut lock(store))
    })
    .await
    .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
}

fn lock(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Tells every view that a Calendar's Occurrences and the Pending changes
/// moved. Emitting can only fail once the app is shutting down.
fn announce(app: &AppHandle, calendar_ids: Vec<i64>) {
    let _ = app.emit(events::CALENDAR_CHANGED, CalendarChanged { calendar_ids });
    let _ = app.emit(events::PENDING_CHANGED, ());
}

#[tauri::command]
pub async fn list_calendars(accounts: Shared<'_>) -> Result<Vec<CalendarView>, ApiError> {
    with_store(&accounts, |store| contract::list_calendars(store)).await
}

#[tauri::command]
pub async fn get_range(accounts: Shared<'_>, query: RangeQuery) -> Result<RangeView, ApiError> {
    with_store(&accounts, move |store| contract::get_range(store, &query)).await
}

#[tauri::command]
pub async fn get_occurrence(
    accounts: Shared<'_>,
    id: OccurrenceId,
    display_zone: String,
) -> Result<OccurrenceDetail, ApiError> {
    with_store(&accounts, move |store| {
        contract::get_occurrence(store, &id, &display_zone)
    })
    .await
}

#[tauri::command]
pub async fn set_title(
    app: AppHandle,
    accounts: Shared<'_>,
    id: OccurrenceId,
    title: String,
    scope: Scope,
    display_zone: String,
) -> Result<MutationResult, ApiError> {
    let calendar = id.calendar_id;
    let result = with_store(&accounts, move |store| {
        contract::set_title(store, &id, &title, scope, &display_zone)
    })
    .await?;
    announce(&app, vec![calendar]);
    Ok(result)
}

#[tauri::command]
pub async fn delete_event(
    app: AppHandle,
    accounts: Shared<'_>,
    id: OccurrenceId,
    scope: Scope,
    display_zone: String,
) -> Result<MutationResult, ApiError> {
    let calendar = id.calendar_id;
    let result = with_store(&accounts, move |store| {
        contract::delete_event(store, &id, scope, &display_zone)
    })
    .await?;
    announce(&app, vec![calendar]);
    Ok(result)
}

#[tauri::command]
pub async fn undo_change(
    app: AppHandle,
    accounts: Shared<'_>,
    change_id: i64,
) -> Result<(), ApiError> {
    let calendar = with_store(&accounts, move |store| {
        contract::undo_change(store, change_id)
    })
    .await?;
    announce(&app, vec![calendar]);
    Ok(())
}

#[tauri::command]
pub async fn list_pending_changes(
    accounts: Shared<'_>,
) -> Result<Vec<PendingChangeView>, ApiError> {
    with_store(&accounts, |store| contract::list_pending_changes(store)).await
}

#[tauri::command]
pub async fn discard_pending_change(
    app: AppHandle,
    accounts: Shared<'_>,
    change_id: i64,
) -> Result<(), ApiError> {
    let calendar = with_store(&accounts, move |store| {
        contract::discard_pending_change(store, change_id)
    })
    .await?;
    announce(&app, vec![calendar]);
    Ok(())
}

#[tauri::command]
pub async fn retry_pending_change(
    app: AppHandle,
    accounts: Shared<'_>,
    change_id: i64,
) -> Result<(), ApiError> {
    let calendar = with_store(&accounts, move |store| {
        contract::retry_pending_change(store, change_id)
    })
    .await?;
    announce(&app, vec![calendar]);
    Ok(())
}

#[tauri::command]
pub async fn get_sync_status(accounts: Shared<'_>) -> Result<SyncStatus, ApiError> {
    with_store(&accounts, |store| contract::get_sync_status(store)).await
}

/// Whether a "Sync now" is running: a second waits for nothing and
/// returns at once, so two runs never interleave on one Calendar (#78).
#[derive(Default)]
pub struct SyncNow {
    running: AtomicBool,
}

/// One Account's part in a sync.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSynced {
    account_id: i64,
    /// `synced`, `needsLogin` or `failed`.
    outcome: &'static str,
    message: Option<String>,
}

/// Syncs every Account once (push, then pull) and announces the Calendars
/// that may have changed. Background sync on a schedule is the tray's
/// (#42); this is the command the palette runs. Answers `None` when a
/// sync was already running.
#[tauri::command]
pub async fn sync_now(
    app: AppHandle,
    accounts: Shared<'_>,
    sync_now: State<'_, SyncNow>,
) -> Result<Option<Vec<AccountSynced>>, ApiError> {
    if sync_now.running.swap(true, Ordering::AcqRel) {
        return Ok(None);
    }
    let accounts = Arc::clone(&accounts);
    let outcome = spawn_blocking(move || {
        let store = accounts
            .store
            .as_ref()
            .map_err(|message| ApiError::new(ErrorKind::Internal, message.clone()))?;
        accounts
            .setup
            .sync_all(&Sync::new(), store, Timestamp::now())
            .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))
    })
    .await
    .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()));
    sync_now.running.store(false, Ordering::Release);
    let outcomes = outcome??;
    let mut calendar_ids = Vec::new();
    let answer = outcomes
        .into_iter()
        .map(|(account, outcome)| {
            let (outcome, message) = match outcome {
                AccountSync::Synced { calendars } => {
                    calendar_ids.extend(calendars.iter().map(|calendar| calendar.raw()));
                    ("synced", None)
                }
                AccountSync::NeedsLogin => ("needsLogin", None),
                AccountSync::Failed(message) => ("failed", Some(message)),
            };
            AccountSynced {
                account_id: account.raw(),
                outcome,
                message,
            }
        })
        .collect();
    announce(&app, calendar_ids);
    let _ = app.emit(events::SYNC_STATUS_CHANGED, ());
    Ok(Some(answer))
}
