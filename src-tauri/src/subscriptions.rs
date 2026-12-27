// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Subscription commands (issue #366): preview, add, remove and refresh a
//! public calendar followed by URL. No password or keyring is involved;
//! errors use the contract's closed error union and name the host, never
//! the URL.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, State, async_runtime::spawn_blocking};
use tca_core::{
    contract::{ApiError, ErrorKind},
    store::{CalendarId, SubscriptionKind},
};

use crate::{accounts::Accounts, calendar::announce, sync::BackgroundSync};

/// What a URL turned out to be, shown before Subscribe.
#[derive(specta::Type, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionPreview {
    url: String,
    /// `feed` or `caldav`.
    kind: SubscriptionKind,
    name: String,
    /// A feed's Event count; `null` for a CalDAV collection.
    events: Option<u32>,
}

#[derive(specta::Type, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionAdded {
    calendar_id: i64,
    kind: SubscriptionKind,
    name: String,
}

type Shared<'a> = State<'a, Arc<Accounts>>;
type SharedSync<'a, R> = State<'a, Arc<BackgroundSync<R>>>;

/// Runs blocking Subscription work (HTTP, SQLite) off the async runtime.
async fn blocking<R: tauri::Runtime, T: Send + 'static>(
    accounts: &Shared<'_>,
    background: &SharedSync<'_, R>,
    work: impl FnOnce(&Accounts, &BackgroundSync<R>) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let accounts = Arc::clone(accounts);
    let background = Arc::clone(background);
    spawn_blocking(move || work(&accounts, &background))
        .await
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
}

#[tauri::command]
pub async fn preview_subscription<R: tauri::Runtime>(
    _app: AppHandle<R>,
    accounts: Shared<'_>,
    background: SharedSync<'_, R>,
    url: String,
) -> Result<SubscriptionPreview, ApiError> {
    blocking(&accounts, &background, move |a, b| {
        let preview = b.subscriptions.preview(a.store()?, &url)?;
        Ok(SubscriptionPreview {
            url: preview.url,
            kind: preview.kind,
            name: preview.name,
            events: preview.events,
        })
    })
    .await
}

/// Re-checks the URL and saves the Subscription; nothing is saved when the
/// check fails. A feed's Events are stored with it; a CalDAV collection
/// has none until its first pull, which follows in the background.
#[tauri::command]
pub async fn add_subscription<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: SharedSync<'_, R>,
    url: String,
    name: Option<String>,
) -> Result<SubscriptionAdded, ApiError> {
    let (added, pull) = blocking(&accounts, &background, move |a, b| {
        let added =
            b.subscriptions
                .add(a.store()?, &url, name.as_deref(), jiff::Timestamp::now())?;
        // A CalDAV collection has no Events until its first pull.
        let pull = added.kind == SubscriptionKind::CalDav;
        let view = SubscriptionAdded {
            calendar_id: added.calendar.raw(),
            kind: added.kind,
            name: added.name,
        };
        Ok((view, pull))
    })
    .await?;
    announce(&app, vec![added.calendar_id]);
    if pull {
        background.queue_subscription(CalendarId::from_raw(added.calendar_id));
    }
    Ok(added)
}

/// Removes a Subscription with its Calendar, Events and local tracking
/// links; booked Time entries stay in Clockodo.
#[tauri::command]
pub async fn remove_subscription<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    background: SharedSync<'_, R>,
    calendar_id: i64,
) -> Result<(), ApiError> {
    blocking(&accounts, &background, move |a, b| {
        Ok(b.subscriptions
            .remove(a.store()?, CalendarId::from_raw(calendar_id))?)
    })
    .await?;
    announce(&app, vec![calendar_id]);
    Ok(())
}

/// Retry: queues a refresh in the background. Infallible (ADR 0007): the
/// outcome is announced with `calendarChanged` and recorded on the
/// Subscription.
#[tauri::command]
pub fn refresh_subscription<R: tauri::Runtime>(
    _app: AppHandle<R>,
    background: SharedSync<'_, R>,
    calendar_id: i64,
) {
    background.queue_subscription(CalendarId::from_raw(calendar_id));
}
