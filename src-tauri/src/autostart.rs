// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Starting tca at login (#42): the autostart entry, registered with
//! `--hidden` so tca opens into the tray.

use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;
use tca_core::contract::{ApiError, ErrorKind};

/// Why the autostart entry couldn't be read or written, in the UI's words.
fn failure(err: tauri_plugin_autostart::Error) -> ApiError {
    ApiError::new(
        ErrorKind::Internal,
        format!("starting tca at login can't be changed: {err}"),
    )
}

/// Whether tca is set to start at login.
#[tauri::command]
pub fn get_autostart(app: AppHandle) -> Result<bool, ApiError> {
    app.autolaunch().is_enabled().map_err(failure)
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
    .map_err(failure)?;
    launch.is_enabled().map_err(failure)
}
