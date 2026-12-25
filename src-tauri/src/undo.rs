// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Undo and Redo over the one shared history (ADR 0026): this shell hands each
//! action to the domain that made it, so neither domain knows the other.

use tauri::AppHandle;
use tca_core::{
    contract::ApiError,
    history::{Direction, Domain, UndoOutcome, UndoState},
    store::CalendarId,
    undo::{self, UndoResult},
};

use crate::calendar::{Shared, announce, with_store};

#[tauri::command]
pub async fn get_undo_state(accounts: Shared<'_>) -> Result<UndoState, ApiError> {
    with_store(&accounts, |store| Ok(store.history().state())).await
}

/// Reverses the newest action, if `action_id` still names it: a toast left
/// over from an older one reverses nothing.
#[tauri::command]
pub async fn undo(
    app: AppHandle,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_>,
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
pub async fn redo(
    app: AppHandle,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_>,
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

async fn turn(
    app: &AppHandle,
    accounts: &Shared<'_>,
    background: &crate::sync::SharedSync<'_>,
    direction: Direction,
    action_id: u32,
    display_zone: String,
) -> Result<UndoResult, ApiError> {
    let result = with_store(accounts, move |store| {
        let Some(action) = store.history().take(direction, action_id) else {
            return Ok(UndoOutcome::Stale.into());
        };
        match action.domain {
            Domain::Calendar => undo::turn(store, direction, action, &display_zone),
        }
    })
    .await?;
    // Every outcome can change what the next Undo reaches.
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
