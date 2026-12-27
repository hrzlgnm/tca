// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Joining a meeting and copying its link, for the popover and the Reminder
//! notification. The webview names an Occurrence, never a URL, so only a
//! link the core recognized leaves tca (ADR 0012).

use tauri::{AppHandle, async_runtime::spawn_blocking};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_notification::NotificationExt;
use tca_core::{
    contract::{self, ApiError, ErrorKind, OccurrenceId},
    logging::{Category, Field, Level, Operation, Record},
    store::Store,
};

use crate::{
    calendar::{Shared, with_store},
    language::{self, Language},
};

/// The notification about a failed action. The Reminders' ids count up from
/// one and the changed Invitations' down from minus one.
const FAILED_ID: i32 = 0;

#[derive(Clone, Copy)]
pub enum MeetingAction {
    Join,
    Copy,
}

impl MeetingAction {
    fn run<R: tauri::Runtime>(self, app: &AppHandle<R>, url: &str) -> Result<(), ApiError> {
        let (done, kind) = match self {
            // The function, not the plugin: registering that would give the
            // webview a script and commands for opening links.
            Self::Join => (
                tauri_plugin_opener::open_url(url, None::<&str>).is_ok(),
                "join",
            ),
            Self::Copy => (app.clipboard().write_text(url).is_ok(), "copy"),
        };
        if done {
            return Ok(());
        }
        // Never the error's own text: it can carry the link.
        Record::new(Level::Warn, Category::Reminder, Operation::REMINDER)
            .field(Field::Kind(kind))
            .emit();
        Err(ApiError::new(
            ErrorKind::Internal,
            format!("the meeting's {kind} failed"),
        ))
    }

    /// Runs off the notification's thread; a failure shows as a notification
    /// of its own, as the window may be hidden.
    pub fn run_from_notification<R: tauri::Runtime>(self, app: &AppHandle<R>, url: String) {
        let app = app.clone();
        spawn_blocking(move || {
            let Err(err) = self.run(&app, &url) else {
                return;
            };
            let language = language::current(&app);
            let title = language.meeting_failed(self);
            let body = language.internal_failure(err.diagnostic_id.as_deref());
            let _ = app
                .notification()
                .builder()
                .id(FAILED_ID)
                .title(title)
                .body(body)
                .show();
        });
    }
}

fn link_of(
    store: &Store,
    id: &OccurrenceId,
    display_zone: &str,
    language: Language,
) -> Result<String, ApiError> {
    contract::get_occurrence(store, id, display_zone)?
        .meeting_url
        .ok_or_else(|| ApiError::not_found(language.no_meeting_link()))
}

async fn run_action<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    id: OccurrenceId,
    display_zone: String,
    action: MeetingAction,
) -> Result<(), ApiError> {
    let language = language::current(&app);
    let url = with_store(&accounts, move |store| {
        link_of(store, &id, &display_zone, language)
    })
    .await?;
    // Outside the Store's lock: a slow launcher must not hold up the app.
    spawn_blocking(move || action.run(&app, &url))
        .await
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
}

/// Opens the Occurrence's meeting in the system's default browser.
#[tauri::command]
pub async fn join_meeting<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    id: OccurrenceId,
    display_zone: String,
) -> Result<(), ApiError> {
    run_action(app, accounts, id, display_zone, MeetingAction::Join).await
}

/// Puts the Occurrence's meeting link on the clipboard.
#[tauri::command]
pub async fn copy_meeting<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    id: OccurrenceId,
    display_zone: String,
) -> Result<(), ApiError> {
    run_action(app, accounts, id, display_zone, MeetingAction::Copy).await
}
