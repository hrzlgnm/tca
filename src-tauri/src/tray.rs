// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The tray icon (#42): tca stays resident with no window shown, so the
//! Rust core keeps running sync (ADR 0004) and the Reminder planner (#40) -
//! a hidden webview may be throttled, the core is not. The tray's icon and
//! tooltip show whether a sync is running; its menu opens the window, starts
//! a sync, and quits.

use std::sync::{Arc, Mutex};

use tauri::{
    AppHandle, Manager, Wry,
    image::Image,
    include_image,
    menu::{MenuBuilder, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
};

use tca_core::mutex::lock;

use crate::{
    language::{self, Language},
    sync::BackgroundSync,
};

/// The tray icon's id, to find it again on the app handle.
const TRAY_ID: &str = "tca";
const SHOW_ID: &str = "tray.show";
const SYNC_ID: &str = "tray.sync";
const QUIT_ID: &str = "tray.quit";

/// Whether this launch was asked to start in the tray: autostart passes
/// `--hidden`, so logging in does not put a window in front of the work.
pub fn starts_hidden(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|arg| arg == "--hidden")
}

/// What the tray shows: the language and whether a sync runs, each changed on
/// its own, so neither change can bring back the other's old state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TrayState {
    display_name: &'static str,
    language: Language,
    syncing: bool,
}

impl TrayState {
    /// Embedded in the binary, so it needs no icon theme or file at runtime.
    fn icon(self) -> Image<'static> {
        if self.syncing {
            include_image!("./icons/tray-syncing.png")
        } else {
            include_image!("./icons/32x32.png")
        }
    }

    fn tooltip(self) -> String {
        self.language.tray_tooltip(self.display_name, self.syncing)
    }
}

/// The menu's items, kept to relabel them.
struct TrayItems {
    show: MenuItem<Wry>,
    sync: MenuItem<Wry>,
    quit: MenuItem<Wry>,
}

impl TrayItems {
    fn new(app: &tauri::App, state: TrayState) -> tauri::Result<Self> {
        let language = state.language;
        let item = |id, text| MenuItem::with_id(app, id, text, true, None::<&str>);
        Ok(Self {
            show: item(SHOW_ID, language.tray_open())?,
            sync: item(SYNC_ID, language.tray_sync_now())?,
            quit: item(QUIT_ID, language.tray_quit())?,
        })
    }
}

/// The tray's live pieces, managed on the app so a sync can report its
/// activity and a language change can relabel the menu.
pub struct TrayStatus {
    app: AppHandle,
    state: Mutex<TrayState>,
    items: TrayItems,
    tray: TrayIcon<Wry>,
}

impl TrayStatus {
    /// Shows whether a sync is running in the icon and the tooltip.
    pub fn set_syncing(&self, syncing: bool) {
        lock(&self.state).syncing = syncing;
        self.refresh();
    }

    /// Relabels the menu and the tooltip in place.
    pub fn set_language(&self, language: Language) {
        lock(&self.state).language = language;
        self.refresh();
    }

    /// Has the main thread show the state it then finds, so updates from
    /// several threads end on the latest one and none waits holding a lock.
    fn refresh(&self) {
        let app = self.app.clone();
        let _ = self.app.run_on_main_thread(move || {
            if let Some(tray) = app.try_state::<Self>() {
                tray.show_state();
            }
        });
    }

    fn show_state(&self) {
        let state = *lock(&self.state);
        let _ = self.items.show.set_text(state.language.tray_open());
        let _ = self.items.sync.set_text(state.language.tray_sync_now());
        let _ = self.items.quit.set_text(state.language.tray_quit());
        let _ = self.tray.set_icon(Some(state.icon()));
        set_tooltip(&self.tray, &state.tooltip());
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
    let state = TrayState {
        display_name,
        language: language::current(app.handle()),
        syncing: false,
    };
    let items = TrayItems::new(app, state)?;
    let menu = MenuBuilder::new(app)
        .item(&items.show)
        .item(&items.sync)
        .separator()
        .item(&items.quit)
        .build()?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(state.icon())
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
    let tray = tray.build(app)?;
    app.manage(TrayStatus {
        app: app.handle().clone(),
        state: Mutex::new(state),
        items,
        tray,
    });
    Ok(())
}

/// Whether the tray exists: without one, closing the window must quit and a
/// `--hidden` launch must still show it.
pub fn present<R: tauri::Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<TrayStatus>().is_some()
}

/// Ends tca, for the tray's Quit and the command palette's alike. The exit
/// code tells it from a closed window, which leaves tca in the tray.
fn exit<R: tauri::Runtime>(app: &AppHandle<R>) {
    app.exit(0);
}

/// "Quit" from the command palette: ends tca at once, with a tray or without.
#[tauri::command]
pub fn quit<R: tauri::Runtime>(app: AppHandle<R>) {
    exit(&app);
}

/// Shows the main window, raising it over others: the tray's "Open" and
/// a second launch both land here.
pub fn show_main_window<R: tauri::Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// The tray's left click: hides a shown window, brings back a hidden one
/// (a minimized window counts as shown, so it is restored instead).
fn toggle_main_window<R: tauri::Runtime>(app: &AppHandle<R>) {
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
    use super::{TrayState, present, show_main_window, starts_hidden, toggle_main_window};
    use crate::language::Language;

    fn idle(display_name: &'static str) -> TrayState {
        TrayState {
            display_name,
            language: Language::English,
            syncing: false,
        }
    }

    #[test]
    fn tooltip_names_the_app_and_its_sync_state() {
        for (display_name, busy) in [
            ("tca", "tca - syncing"),
            ("tca (dev)", "tca (dev) - syncing"),
        ] {
            let mut state = idle(display_name);
            assert_eq!(state.tooltip(), display_name);
            state.syncing = true;
            assert_eq!(state.tooltip(), busy);
        }
    }

    #[test]
    fn idle_and_syncing_show_different_icons_of_the_same_size() {
        let mut state = idle("tca");
        let idle_icon = state.icon();
        state.syncing = true;
        let syncing_icon = state.icon();
        for icon in [&idle_icon, &syncing_icon] {
            assert_eq!((icon.width(), icon.height()), (32, 32));
            assert!(icon.rgba().iter().any(|&byte| byte != 0));
        }
        assert_ne!(idle_icon.rgba(), syncing_icon.rgba());
    }

    #[test]
    fn a_language_change_while_syncing_outlives_the_next_sync_update() {
        let mut state = idle("tca");
        state.syncing = true;
        state.language = Language::German;
        assert_eq!(state.tooltip(), "tca - wird synchronisiert");
        state.syncing = false;
        assert_eq!(state.tooltip(), "tca");
    }

    #[test]
    fn generic_tray_helpers_do_nothing_without_a_tray() {
        let shell = crate::test_support::Shell::new();
        assert!(!present(&shell.handle()));
        show_main_window(&shell.handle());
        toggle_main_window(&shell.handle());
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
