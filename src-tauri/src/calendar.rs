// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Calendar commands (ADR 0007): thin wrappers over `tca_core::contract`.
//! Reads answer with joined data; mutations are applied by the core and
//! then announced as events, so every open view re-pulls.

use std::sync::Arc;

use tauri::{AppHandle, State, async_runtime::spawn_blocking};
use tauri_specta::Event;
use tca_core::{
    attendees::AttendeeInput,
    contract::{
        self, ApiError, CalendarChanged, CalendarRangeQuery, CalendarRangeView, CalendarView,
        CategoryColorView, ErrorKind, EventFields, FreeBusyView, LearnedContactView,
        MutationResult, NewEvent, OccurrenceDetail, OccurrenceId, PendingChangeView,
        PersonSuggestion, Scope, SyncStatus,
    },
    free_busy,
    invitation_changes::{self, InvitationChange},
    mutex::lock,
    store::{CalendarId, Store},
};

use crate::{
    accounts::Accounts,
    bindings::events::{CalendarChangedEvent, PendingChangedEvent, UndoStateChangedEvent},
    language::ActiveLanguage,
};

pub(crate) type Shared<'a> = State<'a, Arc<Accounts>>;

/// Runs blocking store work off the async runtime, with the store locked.
pub(crate) async fn with_store<T: Send + 'static>(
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

/// Tells every view that a Calendar's Occurrences and the Pending changes
/// moved. Emitting can only fail once the app is shutting down.
pub(crate) fn announce<R: tauri::Runtime>(app: &AppHandle<R>, calendar_ids: Vec<i64>) {
    let _ = CalendarChangedEvent(CalendarChanged { calendar_ids }).emit(app);
    let _ = PendingChangedEvent.emit(app);
    let _ = UndoStateChangedEvent.emit(app);
}

#[tauri::command]
pub async fn remove_calendar<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    calendar_id: i64,
) -> Result<(), ApiError> {
    let result = with_store(&accounts, move |store| {
        contract::remove_calendar(store, calendar_id)
    })
    .await;
    if result.is_ok() {
        announce(&app, vec![calendar_id]);
    }
    result
}

#[tauri::command]
pub async fn list_calendars(accounts: Shared<'_>) -> Result<Vec<CalendarView>, ApiError> {
    with_store(&accounts, |store| contract::list_calendars(store)).await
}

#[tauri::command]
pub async fn set_calendar_color<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    calendar_id: i64,
    color: String,
) -> Result<(), ApiError> {
    let result = with_store(&accounts, move |store| {
        contract::set_calendar_color(store, calendar_id, &color)
    })
    .await;
    if result.is_ok() {
        announce(&app, vec![calendar_id]);
    }
    result
}

#[tauri::command]
pub async fn get_category_colors(accounts: Shared<'_>) -> Result<Vec<CategoryColorView>, ApiError> {
    with_store(&accounts, |store| contract::get_category_colors(store)).await
}

#[tauri::command]
pub async fn list_known_categories(accounts: Shared<'_>) -> Result<Vec<String>, ApiError> {
    with_store(&accounts, |store| contract::list_known_categories(store)).await
}

#[tauri::command]
pub async fn list_attendee_suggestions(
    accounts: Shared<'_>,
    calendar_id: i64,
    now: String,
) -> Result<Vec<PersonSuggestion>, ApiError> {
    with_store(&accounts, move |store| {
        contract::list_attendee_suggestions(store, calendar_id, &now)
    })
    .await
}

#[tauri::command]
pub async fn list_learned_contacts(
    accounts: Shared<'_>,
) -> Result<Vec<LearnedContactView>, ApiError> {
    with_store(&accounts, |store| contract::list_learned_contacts(store)).await
}

#[tauri::command]
pub async fn edit_learned_contact(
    accounts: Shared<'_>,
    calendar_id: i64,
    email: String,
    new_email: String,
    name: Option<String>,
) -> Result<LearnedContactView, ApiError> {
    with_store(&accounts, move |store| {
        contract::edit_learned_contact(store, calendar_id, &email, &new_email, name.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn delete_learned_contact(
    accounts: Shared<'_>,
    calendar_id: i64,
    email: String,
) -> Result<(), ApiError> {
    with_store(&accounts, move |store| {
        contract::delete_learned_contact(store, calendar_id, &email)
    })
    .await
}

#[tauri::command]
pub async fn set_category_color<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    name: String,
    color: Option<String>,
) -> Result<(), ApiError> {
    with_store(&accounts, move |store| {
        contract::set_category_color(store, &name, color)
    })
    .await?;
    // A colour is a display preference: no Calendar changed, but every view
    // showing one re-pulls (an empty list says exactly that).
    let _ = CalendarChangedEvent(CalendarChanged {
        calendar_ids: vec![],
    })
    .emit(&app);
    Ok(())
}

#[tauri::command]
pub async fn set_calendar_disabled<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    calendar_id: i64,
    disabled: bool,
) -> Result<(), ApiError> {
    with_store(&accounts, move |store| {
        contract::set_calendar_disabled(store, calendar_id, disabled)
    })
    .await?;
    announce(&app, vec![calendar_id]);
    if !disabled {
        // Re-enabling syncs that Calendar immediately (its Account's sync
        // run refreshes first, reconciling server-side renames/deletions).
        background.queue_calendar(CalendarId::from_raw(calendar_id));
    }
    Ok(())
}

#[tauri::command]
pub async fn set_calendar_display_name<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    calendar_id: i64,
    display_name: String,
) -> Result<(), ApiError> {
    with_store(&accounts, move |store| {
        contract::set_calendar_display_name(store, calendar_id, &display_name)
    })
    .await?;
    announce(&app, vec![calendar_id]);
    Ok(())
}

#[tauri::command]
pub async fn set_calendar_default_reminder<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    calendar_id: i64,
    default_reminder: Option<i64>,
) -> Result<(), ApiError> {
    with_store(&accounts, move |store| {
        contract::set_calendar_default_reminder(store, calendar_id, default_reminder)
    })
    .await?;
    announce(&app, vec![calendar_id]);
    Ok(())
}

#[tauri::command]
pub async fn set_calendar_reminder<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    calendar_id: i64,
    timed: Option<i64>,
    all_day: Option<i64>,
    silenced: bool,
) -> Result<(), ApiError> {
    with_store(&accounts, move |store| {
        contract::set_calendar_reminder(store, calendar_id, timed, all_day, silenced)
    })
    .await?;
    announce(&app, vec![calendar_id]);
    Ok(())
}

#[tauri::command]
pub async fn set_calendar_default<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    calendar_id: i64,
) -> Result<(), ApiError> {
    with_store(&accounts, move |store| {
        contract::set_calendar_default(store, calendar_id)
    })
    .await?;
    announce(&app, vec![calendar_id]);
    Ok(())
}

#[tauri::command]
pub async fn set_calendar_hidden<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    calendar_id: i64,
    hidden: bool,
) -> Result<(), ApiError> {
    let result = with_store(&accounts, move |store| {
        contract::set_calendar_hidden(store, calendar_id, hidden)
    })
    .await;
    if result.is_ok() {
        announce(&app, vec![calendar_id]);
    }
    result
}

#[tauri::command]
pub async fn get_calendar_range(
    accounts: Shared<'_>,
    query: CalendarRangeQuery,
) -> Result<CalendarRangeView, ApiError> {
    with_store(&accounts, move |store| {
        contract::get_calendar_range(store, &query)
    })
    .await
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
pub async fn create_event<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    event: NewEvent,
    display_zone: String,
) -> Result<MutationResult, ApiError> {
    let calendar = event.calendar_id;
    let result = with_store(&accounts, move |store| {
        contract::create_event(store, &event, &display_zone)
    })
    .await?;
    announce(&app, vec![calendar]);
    background.queue_calendar(CalendarId::from_raw(calendar));
    Ok(result)
}

#[tauri::command]
pub async fn update_event<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    id: OccurrenceId,
    fields: EventFields,
    scope: Scope,
    display_zone: String,
) -> Result<MutationResult, ApiError> {
    let calendar = id.calendar_id;
    // A move changes two Calendars: both are told, and both are queued
    // for a push (the Move's own push creates in the target and deletes
    // in the source, in either order).
    let mut calendars = vec![calendar];
    if let Some(target) = fields.calendar_id
        && target != calendar
    {
        calendars.push(target);
    }
    let result = with_store(&accounts, move |store| {
        contract::update_event(store, &id, &fields, scope, &display_zone)
    })
    .await?;
    announce(&app, calendars.clone());
    background.queue_calendars(calendars.into_iter().map(CalendarId::from_raw));
    Ok(result)
}

#[tauri::command]
pub async fn reply_event<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    id: OccurrenceId,
    partstat: contract::Partstat,
    scope: Scope,
    display_zone: String,
) -> Result<MutationResult, ApiError> {
    let calendar = id.calendar_id;
    let result = with_store(&accounts, move |store| {
        contract::reply_event(store, &id, partstat, scope, &display_zone)
    })
    .await?;
    announce(&app, vec![calendar]);
    background.queue_calendar(CalendarId::from_raw(calendar));
    Ok(result)
}

#[tauri::command]
pub async fn retry_reply<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    id: OccurrenceId,
    display_zone: String,
) -> Result<MutationResult, ApiError> {
    let calendar = id.calendar_id;
    let result = with_store(&accounts, move |store| {
        contract::retry_reply(store, &id, &display_zone)
    })
    .await?;
    announce(&app, vec![calendar]);
    background.queue_calendar(CalendarId::from_raw(calendar));
    Ok(result)
}

/// Settles an Invitation's changes as seen, unless newer ones than `shown`
/// have arrived: the announcement then brings those to the popover.
#[tauri::command]
pub async fn dismiss_invitation_changes<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    id: OccurrenceId,
    shown: Vec<InvitationChange>,
    display_zone: String,
) -> Result<(), ApiError> {
    let calendar = id.calendar_id;
    with_store(&accounts, move |store| {
        invitation_changes::dismiss_invitation_changes(store, &id, &shown, &display_zone)
    })
    .await?;
    announce(&app, vec![calendar]);
    Ok(())
}

#[tauri::command]
pub async fn retry_invitation<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    id: OccurrenceId,
    address: String,
    display_zone: String,
) -> Result<MutationResult, ApiError> {
    let calendar = id.calendar_id;
    let result = with_store(&accounts, move |store| {
        contract::retry_invitation(store, &id, &address, &display_zone)
    })
    .await?;
    announce(&app, vec![calendar]);
    background.queue_calendar(CalendarId::from_raw(calendar));
    Ok(result)
}

#[tauri::command]
pub async fn delete_event<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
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
    background.queue_calendar(CalendarId::from_raw(calendar));
    Ok(result)
}

/// The destination Calendar of the Move `change_id` names, if it is
/// one: discarding it restores the source (possibly as a fresh Create
/// owing a push), so the destination is announced too and the source
/// is queued for a push.
async fn move_destination(accounts: &Shared<'_>, change_id: i64) -> Option<i64> {
    with_store(accounts, move |store| {
        Ok(store
            .pending_changes()
            .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
            .iter()
            .find(|change| change.id.raw() == change_id && change.kind == "move")
            .and_then(|change| {
                change
                    .intent
                    .get("calendar_id")
                    .and_then(|value| value.as_i64())
            }))
    })
    .await
    .ok()
    .flatten()
}

/// Asks when the attendees are free, with the user's own busy time:
/// `from`/`to` are wall clock in the Display zone. A server that can't be
/// asked leaves the dialog usable and says why in `unavailable`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_free_busy(
    accounts: Shared<'_>,
    active: State<'_, ActiveLanguage>,
    calendar_id: i64,
    attendees: Vec<AttendeeInput>,
    from: String,
    to: String,
    display_zone: String,
    exclude: Option<OccurrenceId>,
) -> Result<FreeBusyView, ApiError> {
    let language = active.language();
    let accounts = Arc::clone(&accounts);
    spawn_blocking(move || {
        let store = accounts
            .store
            .as_ref()
            .map_err(|message| ApiError::new(ErrorKind::Internal, message.clone()))?;
        // The keyring is read outside the store lock, and only for the
        // Account that owns the Calendar.
        let account = {
            let store = lock(store);
            let calendar = store
                .calendar(CalendarId::from_raw(calendar_id))?
                .ok_or_else(|| ApiError::not_found(language.calendar_gone()))?;
            match calendar.account {
                Some(id) => store.account(id)?,
                None => None,
            }
        };
        let login = account.and_then(|account| {
            accounts
                .setup
                .password(&account)
                .ok()
                .flatten()
                .map(|password| free_busy::Login {
                    username: account.username.clone(),
                    password,
                })
        });
        free_busy::query(
            store,
            login.as_ref(),
            CalendarId::from_raw(calendar_id),
            &attendees,
            &from,
            &to,
            &display_zone,
            exclude.as_ref(),
        )
    })
    .await
    .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
}

#[tauri::command]
pub async fn list_pending_changes(
    accounts: Shared<'_>,
) -> Result<Vec<PendingChangeView>, ApiError> {
    with_store(&accounts, |store| contract::list_pending_changes(store)).await
}

#[tauri::command]
pub async fn discard_pending_change<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    change_id: i64,
) -> Result<(), ApiError> {
    let destination = move_destination(&accounts, change_id).await;
    let calendar = with_store(&accounts, move |store| {
        contract::discard_pending_change(store, change_id)
    })
    .await?;
    let mut calendars = vec![calendar];
    if let Some(destination) = destination {
        calendars.push(destination);
        background.queue_calendar(CalendarId::from_raw(calendar));
    }
    announce(&app, calendars);
    Ok(())
}

#[tauri::command]
pub async fn retry_pending_change<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    change_id: i64,
) -> Result<(), ApiError> {
    let calendar = with_store(&accounts, move |store| {
        contract::retry_pending_change(store, change_id)
    })
    .await?;
    announce(&app, vec![calendar]);
    // The retry cleared the backoff; push without waiting for the timer.
    background.queue_calendar(CalendarId::from_raw(calendar));
    Ok(())
}

#[tauri::command]
pub async fn get_sync_status(accounts: Shared<'_>) -> Result<SyncStatus, ApiError> {
    with_store(&accounts, |store| contract::get_sync_status(store)).await
}
