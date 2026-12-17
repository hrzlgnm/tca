// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Starting tca at login (#42): the autostart entry, registered with
//! `--hidden` so tca opens into the tray.

use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;
use tca_core::contract::{ApiError, ErrorKind};

/// Why the login entry couldn't be read, in the UI's words.
fn unreadable(err: tauri_plugin_autostart::Error) -> ApiError {
    ApiError::new(
        ErrorKind::Internal,
        format!("tca can't read its login entry: {err}"),
    )
}

/// Why the login entry couldn't be changed, in the UI's words.
fn unchanged(err: tauri_plugin_autostart::Error) -> ApiError {
    ApiError::new(
        ErrorKind::Internal,
        format!("tca can't change its login entry: {err}"),
    )
}

/// Whether tca is set to start at login.
#[tauri::command]
pub fn get_autostart(app: AppHandle) -> Result<bool, ApiError> {
    app.autolaunch().is_enabled().map_err(unreadable)
}

/// Turns starting at login on or off, returning the state the system has
/// now (the entry is written before it is read back).
#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, ApiError> {
    let launch = app.autolaunch();
    if enabled {
        launch.enable()
    } else {
        launch.disable()
    }
    .map_err(unchanged)?;
    launch.is_enabled().map_err(unreadable)
}
