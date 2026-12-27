// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Undo and Redo over the one shared history (ADR 0026): this shell hands each
//! action to the domain that made it, so neither domain knows the other.

use std::sync::Mutex;

use tauri::AppHandle;
use tauri_specta::Event as _;
use tca_core::{
    contract::ApiError,
    history::{Direction, Domain, Obstacle, UndoOutcome, UndoState},
    mutex::lock,
    store::{CalendarId, Store},
    tracking,
    undo::{self, UndoResult},
};

use crate::{
    bindings::events::{ClockodoChangedEvent, TimeEntriesChangedEvent},
    calendar::{Shared, announce, with_store},
    time_tracker::tracking as tracking_work,
};

#[tauri::command]
pub async fn get_undo_state(accounts: Shared<'_>) -> Result<UndoState, ApiError> {
    with_store(&accounts, |store| Ok(store.history().state())).await
}

/// Reverses the newest action, if `action_id` still names it: a toast left
/// over from an older one reverses nothing.
#[tauri::command]
pub async fn undo<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    action_id: u32,
    display_zone: String,
) -> Result<UndoResult, ApiError> {
    turn(
        &app,
        &accounts,
        &background,
        Direction::Undo,
        action_id,
        display_zone,
    )
    .await
}

/// Applies the action the latest Undo reversed again, if `action_id` still
/// names it.
#[tauri::command]
pub async fn redo<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    action_id: u32,
    display_zone: String,
) -> Result<UndoResult, ApiError> {
    turn(
        &app,
        &accounts,
        &background,
        Direction::Redo,
        action_id,
        display_zone,
    )
    .await
}

async fn turn<R: tauri::Runtime>(
    app: &AppHandle<R>,
    accounts: &Shared<'_>,
    background: &crate::sync::SharedSync<'_, R>,
    direction: Direction,
    action_id: u32,
    display_zone: String,
) -> Result<UndoResult, ApiError> {
    let (domain, result) = tracking_work(app, accounts, move |accounts| {
        let store = accounts.store()?;
        let started = lock(store).history().start(direction, action_id);
        let action = match started {
            Ok(action) => action,
            Err(outcome) => return Ok((None, outcome.into())),
        };
        let _running = Running(store);
        let domain = action.domain;
        let result = match domain {
            Domain::Calendar => undo::turn(&mut lock(store), direction, action, &display_zone)?,
            Domain::Tracking => {
                tracking::undo::turn(&accounts.tracker, store, direction, action, &display_zone)?
                    .into()
            }
        };
        Ok((Some(domain), result))
    })
    .await
    // Every outcome can change what the next Undo reaches.
    .inspect_err(|_| announce(app, Vec::new()))?;
    if domain == Some(Domain::Tracking) {
        let _ = TimeEntriesChangedEvent.emit(app);
        if let UndoOutcome::Failed {
            obstacle: Obstacle::TrackerNeedsLogin,
            ..
        } = result.outcome
        {
            let _ = ClockodoChangedEvent.emit(app);
        }
    }
    let changed: Vec<i64> = result
        .changed
        .iter()
        .flat_map(|changed| &changed.removed)
        .map(|id| id.calendar_id)
        .collect();
    announce(app, changed.clone());
    background.queue_calendars(changed.into_iter().map(CalendarId::from_raw));
    Ok(result)
}

/// Lets the next Undo or Redo start, however this one ends.
struct Running<'a>(&'a Mutex<Store>);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        lock(self.0).history().finish();
    }
}
