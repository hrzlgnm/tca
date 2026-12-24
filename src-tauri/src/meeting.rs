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

use crate::calendar::{Shared, with_store};

/// The notification about a failed action. The Reminders' ids count up from
/// one and the changed Invitations' down from minus one.
const FAILED_ID: i32 = 0;

#[derive(Clone, Copy)]
pub enum MeetingAction {
    Join,
    Copy,
}

impl MeetingAction {
    fn run(self, app: &AppHandle, url: &str) -> Result<(), ApiError> {
        let (done, message) = match self {
            // The function, not the plugin: registering that would give the
            // webview a script and commands for opening links.
            Self::Join => (
                tauri_plugin_opener::open_url(url, None::<&str>).is_ok(),
                "The meeting could not be opened in the browser",
            ),
            Self::Copy => (
                app.clipboard().write_text(url).is_ok(),
                "The meeting link could not be copied",
            ),
        };
        if done {
            return Ok(());
        }
        // Never the error's own text: it can carry the link.
        Record::new(Level::Warn, Category::Reminder, Operation::REMINDER)
            .field(Field::Kind(match self {
                Self::Join => "join",
                Self::Copy => "copy",
            }))
            .emit();
        Err(ApiError::new(ErrorKind::Internal, message))
    }

    /// Runs off the notification's thread; a failure shows as a notification
    /// of its own, as the window may be hidden.
    pub fn run_from_notification(self, app: &AppHandle, url: String) {
        let app = app.clone();
        spawn_blocking(move || {
            if let Err(err) = self.run(&app, &url) {
                let _ = app
                    .notification()
                    .builder()
                    .id(FAILED_ID)
                    .title(err.message)
                    .show();
            }
        });
    }
}

fn link_of(store: &Store, id: &OccurrenceId, display_zone: &str) -> Result<String, ApiError> {
    contract::get_occurrence(store, id, display_zone)?
        .meeting_url
        .ok_or_else(|| ApiError::not_found("This Event no longer has a meeting link"))
}

async fn act(
    app: AppHandle,
    accounts: Shared<'_>,
    id: OccurrenceId,
    display_zone: String,
    action: MeetingAction,
) -> Result<(), ApiError> {
    let url = with_store(&accounts, move |store| link_of(store, &id, &display_zone)).await?;
    // Outside the Store's lock: a slow launcher must not hold up the app.
    spawn_blocking(move || action.run(&app, &url))
        .await
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
}

/// Opens the Occurrence's meeting in the system's default browser.
#[tauri::command]
pub async fn join_meeting(
    app: AppHandle,
    accounts: Shared<'_>,
    id: OccurrenceId,
    display_zone: String,
) -> Result<(), ApiError> {
    act(app, accounts, id, display_zone, MeetingAction::Join).await
}

/// Puts the Occurrence's meeting link on the clipboard.
#[tauri::command]
pub async fn copy_meeting(
    app: AppHandle,
    accounts: Shared<'_>,
    id: OccurrenceId,
    display_zone: String,
) -> Result<(), ApiError> {
    act(app, accounts, id, display_zone, MeetingAction::Copy).await
}
