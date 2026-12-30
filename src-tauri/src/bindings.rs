// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The IPC contract in one place: every command the frontend may call and
//! every event it may listen to, exported to TypeScript (ADR 0023). The
//! handler and the generated bindings come from the same list, so a command
//! or event cannot exist on one side only.

use tauri_specta::{Builder, collect_commands, collect_events};

/// The event payloads the core emits. Each type's name is the Tauri event
/// name, and its payload is the contract type the frontend receives.
pub mod events {
    use serde::Serialize;
    use tauri_specta::Event;
    use tca_core::contract;

    #[derive(Clone, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "calendarChanged")]
    pub struct CalendarChangedEvent(pub contract::CalendarChanged);

    #[derive(Clone, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "syncStatusChanged")]
    pub struct SyncStatusChangedEvent(pub contract::SyncActivity);

    #[derive(Clone, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "syncOutcome")]
    pub struct SyncOutcomeEvent(pub contract::SyncOutcome);

    #[derive(Clone, Copy, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "pendingChanged")]
    pub struct PendingChangedEvent;

    /// The actions Undo and Redo would turn may be another one now.
    #[derive(Clone, Copy, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "undoStateChanged")]
    pub struct UndoStateChangedEvent;

    #[derive(Clone, Copy, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "timeEntriesChanged")]
    pub struct TimeEntriesChangedEvent;

    #[derive(Clone, Copy, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "clockodoChanged")]
    pub struct ClockodoChangedEvent;

    #[derive(Clone, Copy, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "startupRemindersReady")]
    pub struct StartupRemindersReadyEvent;

    #[derive(Clone, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "openOccurrence")]
    pub struct OpenOccurrenceEvent(pub contract::OccurrenceId);

    #[derive(Clone, Copy, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "openReminders")]
    pub struct OpenRemindersEvent(pub i32);

    /// The window, the tray and the notifications changed language.
    #[derive(Clone, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "languageChanged")]
    pub struct LanguageChangedEvent(pub contract::LanguageState);

    #[derive(Clone, Copy, Debug, Serialize, specta::Type, Event)]
    #[tauri_specta(event_name = "icsOpened")]
    pub struct IcsOpenedEvent;
}

/// The one list of commands and events: it registers the app's handler and
/// produces the committed `src/bindings.ts`.
pub fn builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        // Ids and counts cross as JSON numbers, as the hand mirror typed them:
        // they stay far below 2^53, so `number` is exact where it matters.
        .dangerously_cast_bigints_to_number()
        // One type per DTO: the UI reads and writes the same shape, with
        // fields optional exactly where serde accepts them missing.
        .disable_serde_phases()
        .commands(collect_commands![
            crate::accounts::preview_account_setup,
            crate::accounts::add_account,
            crate::accounts::list_accounts,
            crate::accounts::log_in_again,
            crate::accounts::set_account_alias_addresses,
            crate::accounts::remove_account,
            crate::subscriptions::preview_subscription,
            crate::subscriptions::add_subscription,
            crate::subscriptions::remove_subscription,
            crate::subscriptions::refresh_subscription,
            crate::calendar::list_calendars,
            crate::calendar::set_calendar_color,
            crate::calendar::get_category_colors,
            crate::calendar::list_known_categories,
            crate::calendar::list_attendee_suggestions,
            crate::calendar::list_learned_contacts,
            crate::calendar::edit_learned_contact,
            crate::calendar::delete_learned_contact,
            crate::calendar::set_category_color,
            crate::calendar::set_calendar_hidden,
            crate::calendar::set_calendar_default,
            crate::calendar::set_calendar_default_reminder,
            crate::calendar::set_calendar_reminder,
            crate::calendar::set_calendar_disabled,
            crate::calendar::set_calendar_display_name,
            crate::calendar::remove_calendar,
            crate::calendar::get_calendar_range,
            crate::calendar::get_occurrence,
            crate::calendar::get_free_busy,
            crate::calendar::create_event,
            crate::calendar::update_event,
            crate::calendar::reply_event,
            crate::calendar::retry_reply,
            crate::calendar::retry_invitation,
            crate::calendar::dismiss_invitation_changes,
            crate::calendar::delete_event,
            crate::undo::get_undo_state,
            crate::undo::undo,
            crate::undo::redo,
            crate::calendar::list_pending_changes,
            crate::calendar::discard_pending_change,
            crate::calendar::retry_pending_change,
            crate::calendar::get_sync_status,
            crate::sync::sync_now,
            crate::tray::quit,
            crate::sync::sync_activity,
            crate::sync::sync_outcomes,
            crate::sync::acknowledge_sync_outcome,
            crate::time_tracker::get_clockodo_status,
            crate::time_tracker::connect_clockodo,
            crate::time_tracker::disconnect_clockodo,
            crate::time_tracker::refresh_time_entries,
            crate::time_tracker::get_time_tracking_range,
            crate::time_tracker::get_clockodo_pickers,
            crate::time_tracker::get_clockodo_booking_pickers,
            crate::time_tracker::get_customer_booking_preferences,
            crate::time_tracker::set_customer_booking_project_default,
            crate::time_tracker::clear_customer_booking_project_default,
            crate::time_tracker::set_customer_booking_service_default,
            crate::time_tracker::clear_customer_booking_service_default,
            crate::time_tracker::set_customer_hidden_from_picker,
            crate::time_tracker::get_time_customer_colors,
            crate::time_tracker::set_time_customer_color,
            crate::time_tracker::get_tracking_suggestion,
            crate::time_tracker::get_last_used_choice,
            crate::time_tracker::book_tracking,
            crate::time_tracker::update_time_entry,
            crate::time_tracker::delete_time_entry,
            crate::time_tracker::book_absence,
            crate::meeting::join_meeting,
            crate::meeting::copy_meeting,
            crate::reminders::get_due_reminders,
            crate::reminders::get_reminder_sound,
            crate::reminders::set_reminder_sound,
            crate::reminders::startup_reminders_ready,
            crate::reminders::snooze_reminder,
            crate::reminders::summary_reminders,
            crate::reminders::recent_reminders,
            crate::reminders::dismiss_reminder,
            crate::language::get_language,
            crate::language::set_language,
            crate::spell::check_spelling,
            crate::spell::spell_model_enabled,
            crate::spell::import_known_words,
            crate::autostart::get_autostart,
            crate::autostart::set_autostart,
            crate::import::preview_ics_import,
            crate::import::import_ics,
            crate::import::take_opened_ics,
            crate::identity::get_app_version,
            crate::update::can_auto_update,
            crate::update::restart_pending,
            crate::update::restart,
            crate::logging::forward_frontend_log,
        ])
        .events(collect_events![
            events::CalendarChangedEvent,
            events::SyncStatusChangedEvent,
            events::SyncOutcomeEvent,
            events::PendingChangedEvent,
            events::UndoStateChangedEvent,
            events::TimeEntriesChangedEvent,
            events::ClockodoChangedEvent,
            events::StartupRemindersReadyEvent,
            events::OpenOccurrenceEvent,
            events::OpenRemindersEvent,
            events::LanguageChangedEvent,
            events::IcsOpenedEvent,
        ])
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use specta_typescript::Typescript;

    const COMMITTED: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/bindings.ts");

    fn export(path: &Path) {
        super::builder()
            .export(
                Typescript::default()
                    .header("// Copyright 2026 hrzlgnm\n// SPDX-License-Identifier: MIT\n"),
                path,
            )
            .expect("the bindings export");
    }

    /// Writes the bindings; CI runs it and fails on a diff. Ignored by
    /// default because it rewrites a source file.
    #[test]
    #[ignore = "writes src/bindings.ts; run by the binding drift check"]
    fn export_typescript() {
        export(Path::new(COMMITTED));
    }

    #[test]
    fn the_committed_bindings_are_current() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("bindings.ts");
        export(&path);
        let exported = std::fs::read_to_string(&path).expect("the exported bindings");
        let committed = std::fs::read_to_string(COMMITTED).expect("the committed bindings");
        // Not assert_eq: it would print both files whole.
        let same = exported
            .split_inclusive('\n')
            .zip(committed.split_inclusive('\n'))
            .take_while(|(exported, committed)| exported == committed)
            .count();
        assert!(
            exported == committed,
            "src/bindings.ts is outdated (first difference: line {}); rewrite it with \
             `cargo nextest run -p tca --bin tca --run-ignored only \
             -E 'test(=bindings::tests::export_typescript)'`",
            same + 1,
        );
    }
}
