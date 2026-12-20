// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Prevents an additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod autostart;
mod calendar;
mod identity;
mod import;
mod navigation;
mod reminders;
mod spell;
mod subscriptions;
mod sync;
mod time_tracker;
mod tray;

use std::sync::{Arc, Mutex};

use tauri::Manager;
use tca_core::{account::AccountSetup, clockodo::TimeTracker, store::Store};

fn open_store(app: &tauri::App) -> Result<Mutex<Store>, String> {
    // The effective identifier, not the configured one: dev and manually
    // built binaries must never open the release Store (issue #168).
    let data_dir = app
        .path()
        .data_dir()
        .map_err(|err| format!("tca has no folder for its data: {err}"))?;
    let dir = identity::data_dir_for(&data_dir, identity::effective_identifier());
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
    // An autostart launch starts in the tray, not with a window in front.
    let hidden = tray::starts_hidden(std::env::args());
    tauri::Builder::default()
        // Managed before any plugin runs: the single-instance callback can
        // queue an .ics file during setup, before the app's own setup code.
        .manage(import::IcsQueue::default())
        // Must be registered first: a second launch focuses the running instance and exits.
        .plugin(
            tauri_plugin_single_instance::Builder::new()
                .callback(|app, args, cwd| {
                    // A second launch with an .ics file imports it here, in the
                    // running instance (its Store is the only one), and shows
                    // the window so the import is seen.
                    import::queue_launch_args(app, args, std::path::Path::new(&cwd));
                    tray::show_main_window(app);
                })
                // The effective identifier (Linux D-Bus name), so a dev
                // build and the release app can run side by side.
                .dbus_id(identity::effective_identifier().to_string())
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                // Started at login, tca belongs in the tray. (macOS uses the
                // plugin's default LaunchAgent launcher.)
                .args(["--hidden"])
                .build(),
        )
        .setup(move |app| {
            // A store that can't be opened (no data folder, corrupt, or from
            // a newer tca) is reported in the window rather than aborting.
            let store = open_store(app);
            // Installs the platform keyring as the default store; when it
            // can't, Account setup stops with a clear message (decision #13).
            if let Err(err) = keyring::Entry::store_status() {
                eprintln!("tca: no keyring available: {err}");
            }
            let accounts = Arc::new(accounts::Accounts {
                setup: AccountSetup::with_default_keyring(identity::effective_identifier()),
                // Names tca to Clockodo by the effective identifier:
                // development builds send the `.dev` identifier.
                tracker: TimeTracker::with_default_keyring(identity::effective_identifier()),
                store,
            });
            app.manage(Arc::clone(&accounts));
            app.manage(spell::SpellConfig::from_env());
            // Files the desktop opened at launch: read now, in case they are
            // deleted before the window drains them.
            let cwd = std::env::current_dir().unwrap_or_default();
            let opening = import::queue_launch_args(app.handle(), std::env::args(), &cwd);
            // Booking choices for an already-connected tracker, warmed
            // in the background so the first dialog reads the cache
            // instead of fetching on click (#214).
            time_tracker::warm_up_on_startup(app.handle().clone(), Arc::clone(&accounts));
            reminders::start(app.handle().clone(), Arc::clone(&accounts))?;
            // Background sync (issue #104): a full reconcile on start, then
            // every five minutes; commands queue runs as changes land.
            let background = sync::BackgroundSync::new(app.handle().clone(), accounts);
            app.manage(Arc::clone(&background));
            // The tray comes before the first sync, whose activity it shows.
            if let Err(err) = tray::start(app) {
                eprintln!("tca: the tray icon could not be created: {err}");
            }
            // Once everything the page's commands need is in place, and
            // before the first sync, whose outcome nobody hears without it.
            // A `--hidden` launch stays hidden only with a tray to bring it
            // back; a second launch also raises it.
            navigation::open_main_window(
                app,
                identity::is_dev_build().then_some("tca (dev)"),
                // A file to import is shown even when autostart asked for the
                // tray: an import needs to be seen.
                hidden && tray::present(app.handle()) && !opening,
            )?;
            background.start();
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Tray-resident: closing the window hides it, so Reminders and
            // sync keep running. Quitting is the tray's own menu item.
            tauri::WindowEvent::CloseRequested { api, .. }
                if tray::present(window.app_handle()) =>
            {
                api.prevent_close();
                let _ = window.hide();
            }
            // ADR 0004: also sync when the window regains focus.
            tauri::WindowEvent::Focused(true) => {
                if let Some(background) = window.try_state::<Arc<sync::BackgroundSync>>() {
                    background.queue_on_focus();
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            accounts::preview_account_setup,
            accounts::add_account,
            accounts::list_accounts,
            accounts::log_in_again,
            accounts::remove_account,
            subscriptions::preview_subscription,
            subscriptions::add_subscription,
            subscriptions::remove_subscription,
            subscriptions::refresh_subscription,
            calendar::list_calendars,
            calendar::set_calendar_color,
            calendar::get_category_colors,
            calendar::list_known_categories,
            calendar::set_category_color,
            calendar::set_calendar_hidden,
            calendar::set_calendar_default,
            calendar::set_calendar_default_reminder,
            calendar::set_calendar_reminder,
            calendar::set_calendar_disabled,
            calendar::set_calendar_display_name,
            calendar::remove_calendar,
            calendar::get_range,
            calendar::get_occurrence,
            calendar::create_event,
            calendar::update_event,
            calendar::reply_event,
            calendar::retry_reply,
            calendar::delete_event,
            calendar::list_pending_changes,
            calendar::discard_pending_change,
            calendar::retry_pending_change,
            calendar::get_sync_status,
            sync::sync_now,
            sync::sync_activity,
            sync::sync_outcomes,
            sync::acknowledge_sync_outcome,
            time_tracker::get_clockodo_status,
            time_tracker::connect_clockodo,
            time_tracker::disconnect_clockodo,
            time_tracker::refresh_time_entries,
            time_tracker::get_clockodo_pickers,
            time_tracker::get_clockodo_booking_pickers,
            time_tracker::get_customer_booking_preferences,
            time_tracker::set_customer_booking_project_default,
            time_tracker::clear_customer_booking_project_default,
            time_tracker::set_customer_booking_service_default,
            time_tracker::clear_customer_booking_service_default,
            time_tracker::set_customer_hidden_from_picker,
            time_tracker::get_time_customer_colors,
            time_tracker::set_time_customer_color,
            time_tracker::get_tracking_suggestion,
            time_tracker::get_last_used_choice,
            time_tracker::book_tracking,
            time_tracker::update_time_entry,
            time_tracker::delete_time_entry,
            time_tracker::book_absence,
            reminders::get_due_reminders,
            reminders::startup_reminders_ready,
            reminders::snooze_reminder,
            reminders::summary_reminders,
            reminders::recent_reminders,
            reminders::dismiss_reminder,
            spell::check_spelling,
            spell::spell_model_enabled,
            spell::import_known_words,
            autostart::get_autostart,
            autostart::set_autostart,
            import::preview_ics_import,
            import::import_ics,
            import::take_opened_ics,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tca")
        .run(|app, event| match event {
            // With a tray, closing every window must not end tca: it stays
            // resident until the tray's Quit, which exits with a code.
            tauri::RunEvent::ExitRequested {
                api, code: None, ..
            } if tray::present(app) => api.prevent_exit(),
            // macOS hands opened files to the running app as file URLs, at
            // launch or later; the OS only sends files the association was
            // meant for, so their name is not checked.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Opened { urls } => {
                import::queue_urls(app, urls);
                tray::show_main_window(app);
            }
            _ => {}
        });
}
