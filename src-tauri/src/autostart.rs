// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Starting tca at login (#42): the autostart entry, registered with
//! `--hidden` so tca opens into the tray.

use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;
use tca_core::contract::{ApiError, ErrorKind};

use crate::language;

/// Why the login entry couldn't be read, in the UI's words.
fn unreadable<R: tauri::Runtime>(
    app: &AppHandle<R>,
    err: &tauri_plugin_autostart::Error,
) -> ApiError {
    ApiError::new(
        ErrorKind::Internal,
        language::current(app).unreadable_login_entry(&err.to_string()),
    )
}

/// Why the login entry couldn't be changed, in the UI's words.
fn unchanged<R: tauri::Runtime>(
    app: &AppHandle<R>,
    err: &tauri_plugin_autostart::Error,
) -> ApiError {
    ApiError::new(
        ErrorKind::Internal,
        language::current(app).unchanged_login_entry(&err.to_string()),
    )
}

/// Whether tca is set to start at login.
#[tauri::command]
pub fn get_autostart<R: tauri::Runtime>(app: AppHandle<R>) -> Result<bool, ApiError> {
    app.autolaunch()
        .is_enabled()
        .map_err(|err| unreadable(&app, &err))
}

/// Turns starting at login on or off, returning the state the system has
/// now (the entry is written before it is read back).
#[tauri::command]
pub fn set_autostart<R: tauri::Runtime>(
    app: AppHandle<R>,
    enabled: bool,
) -> Result<bool, ApiError> {
    let launch = app.autolaunch();
    if enabled {
        launch.enable()
    } else {
        launch.disable()
    }
    .map_err(|err| unchanged(&app, &err))?;
    launch.is_enabled().map_err(|err| unreadable(&app, &err))
}

#[cfg(test)]
mod tests {
    use super::{unchanged, unreadable};
    use crate::test_support::Shell;
    use tca_core::contract::ErrorKind;

    #[test]
    fn autostart_errors_use_the_active_language_and_map_to_internal() {
        let shell = Shell::new();
        let err = tauri_plugin_autostart::Error::Anyhow("boom".into());
        let read = unreadable(&shell.handle(), &err);
        assert_eq!(read.kind, ErrorKind::Internal);
        assert!(read.message.contains("boom"), "{}", read.message);
        let write = unchanged(&shell.handle(), &err);
        assert_eq!(write.kind, ErrorKind::Internal);
        assert!(write.message.contains("boom"), "{}", write.message);

        crate::test_support::block(crate::language::set_language(
            shell.handle(),
            shell.account_state(),
            tca_core::contract::LanguagePreference::De,
        ))
        .unwrap();
        let read_de = unreadable(&shell.handle(), &err);
        assert!(
            read_de
                .message
                .starts_with("tca kann seinen Autostart-Eintrag nicht lesen")
        );
        let write_de = unchanged(&shell.handle(), &err);
        assert!(
            write_de
                .message
                .starts_with("tca kann seinen Autostart-Eintrag nicht ändern")
        );
    }
}
