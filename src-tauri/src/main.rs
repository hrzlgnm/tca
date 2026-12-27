// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Prevents an additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod autostart;
mod bindings;
mod calendar;
mod identity;
mod import;
mod language;
mod logging;
mod meeting;
mod navigation;
mod reminders;
mod spell;
mod subscriptions;
mod sync;
mod time_tracker;
mod tray;
mod undo;
mod update;

use std::sync::{Arc, Mutex};

use tauri::Manager;
use tca_core::{
    account::AccountSetup,
    logging::{Category, Field, Level, Operation, Record, millis},
    store::Store,
    tracking::clockodo::TimeTracker,
};

#[cfg(test)]
#[path = "shell_commands.rs"]
mod shell_tests;
#[cfg(test)]
mod test_support;

fn open_store<R: tauri::Runtime>(app: &tauri::App<R>) -> Result<Mutex<Store>, String> {
    let language = language::current(app.handle());
    let started = std::time::Instant::now();
    // The effective identifier, not the configured one: dev and manually
    // built binaries must never open the release Store (issue #168).
    let data_dir = app.path().data_dir().map_err(|err| {
        Record::new(Level::Error, Category::Store, Operation::STORE_OPEN)
            .field(Field::Kind("no_data_dir"))
            .field(Field::Millis("duration", millis(started)))
            .emit();
        language.no_data_folder(&err.to_string())
    })?;
    let dir = identity::data_dir_for(&data_dir, identity::effective_identifier());
    if let Err(err) = std::fs::create_dir_all(&dir) {
        Record::new(Level::Error, Category::Store, Operation::STORE_OPEN)
            .with_error(&err)
            .field(Field::Millis("duration", millis(started)))
            .emit();
        return Err(language.uncreatable_folder(&dir.display().to_string(), &err.to_string()));
    }
    let path = dir.join("tca.db");
    match Store::open(&path) {
        Ok(store) => {
            Record::new(Level::Info, Category::Store, Operation::STORE_OPEN)
                .field(Field::Millis("duration", millis(started)))
                .field(Field::Flag("opened", true))
                .emit();
            Ok(Mutex::new(store))
        }
        Err(err) => {
            Record::new(Level::Error, Category::Store, Operation::STORE_OPEN)
                .with_error(&err)
                .field(Field::Millis("duration", millis(started)))
                .emit();
            Err(language.unopenable_store(&path.display().to_string(), &err.to_string()))
        }
    }
}

fn main() {
    // An autostart launch starts in the tray, not with a window in front.
    let hidden = tray::starts_hidden(std::env::args());
    let bindings = bindings::builder();
    let invoke_handler = bindings.invoke_handler();
    tauri::Builder::default()
        // Managed before any plugin runs: the single-instance callback can
        // queue an .ics file during setup, before the app's own setup code.
        .manage(import::IcsQueue::default())
        // The system's language until the store says otherwise.
        .manage(language::ActiveLanguage::from_system())
        // Managed before Tauri's own, which then leaves this one in place.
        .manage(update::restart_env(tauri::Env::default()))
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
        // For Rust alone: the webview has no permission to use it (ADR 0012).
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                // Started at login, tca belongs in the tray. (macOS uses the
                // plugin's default LaunchAgent launcher.)
                .args(["--hidden"])
                .build(),
        )
        .setup(move |app| {
            // The one sink, before the store, workers or UI: everything after
            // this emits into it. A log that cannot open never stops tca.
            let _ = logging::init(app);
            // The startup banner: version and platform, never host, user
            // or path. It is the log's first record.
            Record::new(Level::Info, Category::Startup, Operation::STARTUP)
                .field(Field::Text("version", env!("CARGO_PKG_VERSION")))
                .field(Field::Text("os", std::env::consts::OS))
                .field(Field::Text("arch", std::env::consts::ARCH))
                .field(Field::Flag("debug_build", cfg!(debug_assertions)))
                .emit();
            // Only where tca may update itself (#653): elsewhere the page's
            // permission for these two reaches nothing.
            if update::can_auto_update() {
                app.handle()
                    .plugin(tauri_plugin_updater::Builder::new().build())?;
                app.handle().plugin(tauri_plugin_process::init())?;
            }
            // Before anything can emit: typed events resolve their names here.
            bindings.mount_events(app)?;
            // A store that can't be opened (no data folder, corrupt, or from
            // a newer tca) is reported in the window rather than aborting.
            let store = open_store(app);
            // Before the tray and the notification actions, which start in
            // the saved language.
            if let Ok(store) = &store {
                app.state::<language::ActiveLanguage>().load(store);
            }
            // Installs the platform keyring as the default store; when it
            // can't, Account setup stops with a clear message (decision #13).
            if keyring::Entry::store_status().is_err() {
                Record::new(Level::Warn, Category::Account, Operation::STARTUP)
                    .field(Field::Kind("no_keyring"))
                    .emit();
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
            let display_name = identity::display_name(identity::is_dev_build());
            // The tray comes before the first sync, whose activity it shows.
            if tray::start(app, display_name).is_err() {
                Record::new(Level::Warn, Category::Startup, Operation::STARTUP)
                    .field(Field::Kind("tray"))
                    .emit();
            }
            // Once everything the page's commands need is in place, and
            // before the first sync, whose outcome nobody hears without it.
            // A `--hidden` launch stays hidden only with a tray to bring it
            // back; a second launch also raises it.
            navigation::open_main_window(
                app,
                display_name,
                // A file to import is shown even when autostart asked for the
                // tray: an import needs to be seen.
                hidden && tray::present(app.handle()) && !opening,
            )?;
            background.start();
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Tray-resident: closing the window hides it, so Reminders and
            // sync keep running. Quitting is the tray's or the command
            // palette's Quit.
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
        .invoke_handler(invoke_handler)
        .build(tauri::generate_context!())
        .expect("error while building tca")
        .run(|app, event| match event {
            // With a tray, closing every window must not end tca: it stays
            // resident until the tray's or the command palette's Quit, which
            // exits with a code.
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
