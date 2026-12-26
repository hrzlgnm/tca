// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The tray icon (#42): tca stays resident with no window shown, so the
//! Rust core keeps running sync (ADR 0004) and the Reminder planner (#40) -
//! a hidden webview may be throttled, the core is not. The tray's menu opens
//! the window, starts a sync, shows whether one is running, and quits.

use std::sync::Arc;

use tauri::{
    AppHandle, Manager, Wry,
    menu::{MenuBuilder, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
};

use crate::sync::BackgroundSync;

/// The tray icon's id, to find it again on the app handle.
const TRAY_ID: &str = "tca";
const SHOW_ID: &str = "tray.show";
const STATUS_ID: &str = "tray.status";
const SYNC_ID: &str = "tray.sync";
const QUIT_ID: &str = "tray.quit";

/// Whether this launch was asked to start in the tray: autostart passes
/// `--hidden`, so logging in does not put a window in front of the work.
pub fn starts_hidden(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|arg| arg == "--hidden")
}

/// The tooltip text for a sync state: the display name alone when idle, or
/// marked busy while a sync runs.
fn tooltip_text(display_name: &str, syncing: bool) -> String {
    if syncing {
        format!("{display_name} - syncing")
    } else {
        display_name.to_owned()
    }
}

/// The tray's live pieces, managed on the app so a sync can report its
/// activity to the status line.
pub struct TrayStatus {
    display_name: &'static str,
    status: MenuItem<Wry>,
    tray: TrayIcon<Wry>,
}

impl TrayStatus {
    /// Shows whether a sync is running in the status line and the tooltip.
    pub fn set_syncing(&self, syncing: bool) {
        let _ = self
            .status
            .set_text(if syncing { "Syncing…" } else { "Idle" });
        set_tooltip(&self.tray, &tooltip_text(self.display_name, syncing));
    }
}

/// Applies the tooltip text through the platform's tray property. On Linux
/// the `linux-ksni` backend maps the SNI title into both the item title and
/// the tooltip title, which is what hosts such as Quickshell read; its
/// `tooltip` property alone only fills the tooltip description.
fn set_tooltip(tray: &TrayIcon<Wry>, text: &str) {
    #[cfg(target_os = "linux")]
    let _ = tray.set_title(Some(text));
    #[cfg(not(target_os = "linux"))]
    let _ = tray.set_tooltip(Some(text));
}

/// Builds the tray icon and its menu, manages the live pieces and wires the
/// menu actions. Left click toggles the window (with the `linux-ksni`
/// backend on Linux, tauri 2.13); right click opens the menu.
pub fn start(app: &tauri::App, display_name: &'static str) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, STATUS_ID, "Idle", false, None::<&str>)?;
    let menu = MenuBuilder::new(app)
        .text(SHOW_ID, "Open")
        .item(&status)
        .text(SYNC_ID, "Sync now")
        .separator()
        .text(QUIT_ID, "Quit")
        .build()?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            SHOW_ID => show_main_window(app),
            SYNC_ID => {
                if let Some(background) = app.try_state::<Arc<BackgroundSync>>() {
                    background.queue_all(false);
                }
            }
            QUIT_ID => exit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            // Right click shows the menu and is not reported; a left click
            // toggles the window. Only the release counts, as presses and
            // releases both arrive.
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_main_window(tray.app_handle());
            }
        });
    #[cfg(target_os = "linux")]
    {
        tray = tray.title(display_name);
    }
    #[cfg(not(target_os = "linux"))]
    {
        tray = tray.tooltip(display_name);
    }
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    let tray = tray.build(app)?;
    app.manage(TrayStatus {
        display_name,
        status,
        tray,
    });
    Ok(())
}

/// Whether the tray exists: without one, closing the window must quit and a
/// `--hidden` launch must still show it.
pub fn present(app: &AppHandle) -> bool {
    app.try_state::<TrayStatus>().is_some()
}

/// Ends tca, for the tray's Quit and the command palette's alike. The exit
/// code tells it from a closed window, which leaves tca in the tray.
fn exit(app: &AppHandle) {
    app.exit(0);
}

/// "Quit" from the command palette: ends tca at once, with a tray or without.
#[tauri::command]
pub fn quit(app: AppHandle) {
    exit(&app);
}

/// Shows the main window, raising it over others: the tray's "Open" and
/// a second launch both land here.
pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// The tray's left click: hides a shown window, brings back a hidden one
/// (a minimized window counts as shown, so it is restored instead).
fn toggle_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let minimized = window.is_minimized().unwrap_or(false);
    if window.is_visible().unwrap_or(false) && !minimized {
        let _ = window.hide();
    } else {
        show_main_window(app);
    }
}

#[cfg(test)]
mod tests {
    use super::{starts_hidden, tooltip_text};

    #[test]
    fn tooltip_names_the_app_and_its_sync_state() {
        assert_eq!(tooltip_text("tca", false), "tca");
        assert_eq!(tooltip_text("tca", true), "tca - syncing");
        assert_eq!(tooltip_text("tca (dev)", false), "tca (dev)");
        assert_eq!(tooltip_text("tca (dev)", true), "tca (dev) - syncing");
    }

    #[test]
    fn hidden_is_only_the_autostart_argument() {
        let args = |list: &[&str]| list.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert!(starts_hidden(args(&["tca", "--hidden"])));
        assert!(!starts_hidden(args(&["tca"])));
        // Not a prefix match: only the exact flag the autostart entry passes.
        assert!(!starts_hidden(args(&["tca", "--hidden-window"])));
        assert!(!starts_hidden(args(&["tca", "--hide"])));
    }
}
