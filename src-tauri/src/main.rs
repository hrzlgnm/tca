// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Prevents an additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod calendar;

use std::sync::{Arc, Mutex};

use tauri::Manager;
use tca_core::{account::AccountSetup, store::Store};

fn open_store(app: &tauri::App) -> Result<Mutex<Store>, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|err| format!("tca has no folder for its data: {err}"))?;
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("the folder {} can't be created: {err}", dir.display()))?;
    let path = dir.join("tca.db");
    Store::open(&path).map(Mutex::new).map_err(|err| {
        format!(
            "the calendar store {} can't be opened: {err}",
            path.display()
        )
    })
}

fn main() {
    tauri::Builder::default()
        // Must be registered first: a second launch focuses the running instance and exits.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .setup(|app| {
            // A store that can't be opened (no data folder, corrupt, or from
            // a newer tca) is reported in the window rather than aborting.
            let store = open_store(app);
            // Installs the platform keyring as the default store; when it
            // can't, Account setup stops with a clear message (decision #13).
            if let Err(err) = keyring::Entry::store_status() {
                eprintln!("tca: no keyring available: {err}");
            }
            app.manage(calendar::SyncNow::default());
            app.manage(Arc::new(accounts::Accounts {
                setup: AccountSetup::with_default_keyring(),
                store,
            }));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            accounts::preview_account_setup,
            accounts::add_account,
            accounts::list_accounts,
            accounts::log_in_again,
            accounts::remove_account,
            calendar::list_calendars,
            calendar::get_range,
            calendar::get_occurrence,
            calendar::set_title,
            calendar::delete_event,
            calendar::undo_change,
            calendar::list_pending_changes,
            calendar::discard_pending_change,
            calendar::retry_pending_change,
            calendar::get_sync_status,
            calendar::sync_now,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tca");
}
