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
            crate::accounts::add_account::<tauri::Wry>,
            crate::accounts::list_accounts,
            crate::accounts::log_in_again::<tauri::Wry>,
            crate::accounts::set_account_alias_addresses::<tauri::Wry>,
            crate::accounts::remove_account::<tauri::Wry>,
            crate::subscriptions::preview_subscription::<tauri::Wry>,
            crate::subscriptions::add_subscription::<tauri::Wry>,
            crate::subscriptions::remove_subscription::<tauri::Wry>,
            crate::subscriptions::refresh_subscription::<tauri::Wry>,
            crate::calendar::list_calendars,
            crate::calendar::set_calendar_color::<tauri::Wry>,
            crate::calendar::get_category_colors,
            crate::calendar::list_known_categories,
            crate::calendar::list_attendee_suggestions,
            crate::calendar::list_learned_contacts,
            crate::calendar::edit_learned_contact,
            crate::calendar::delete_learned_contact,
            crate::calendar::set_category_color::<tauri::Wry>,
            crate::calendar::set_calendar_hidden::<tauri::Wry>,
            crate::calendar::set_calendar_default::<tauri::Wry>,
            crate::calendar::set_calendar_default_reminder::<tauri::Wry>,
            crate::calendar::set_calendar_reminder::<tauri::Wry>,
            crate::calendar::set_calendar_disabled::<tauri::Wry>,
            crate::calendar::set_calendar_display_name::<tauri::Wry>,
            crate::calendar::remove_calendar::<tauri::Wry>,
            crate::calendar::get_calendar_range,
            crate::calendar::get_occurrence,
            crate::calendar::get_free_busy,
            crate::calendar::create_event::<tauri::Wry>,
            crate::calendar::update_event::<tauri::Wry>,
            crate::calendar::reply_event::<tauri::Wry>,
            crate::calendar::retry_reply::<tauri::Wry>,
            crate::calendar::retry_invitation::<tauri::Wry>,
            crate::calendar::dismiss_invitation_changes::<tauri::Wry>,
            crate::calendar::delete_event::<tauri::Wry>,
            crate::undo::get_undo_state,
            crate::undo::undo::<tauri::Wry>,
            crate::undo::redo::<tauri::Wry>,
            crate::calendar::list_pending_changes,
            crate::calendar::discard_pending_change::<tauri::Wry>,
            crate::calendar::retry_pending_change::<tauri::Wry>,
            crate::calendar::get_sync_status,
            crate::sync::sync_now::<tauri::Wry>,
            crate::tray::quit::<tauri::Wry>,
            crate::sync::sync_activity::<tauri::Wry>,
            crate::sync::sync_outcomes::<tauri::Wry>,
            crate::sync::acknowledge_sync_outcome::<tauri::Wry>,
            crate::time_tracker::get_clockodo_status,
            crate::time_tracker::connect_clockodo::<tauri::Wry>,
            crate::time_tracker::disconnect_clockodo::<tauri::Wry>,
            crate::time_tracker::refresh_time_entries::<tauri::Wry>,
            crate::time_tracker::get_time_tracking_range::<tauri::Wry>,
            crate::time_tracker::get_clockodo_pickers::<tauri::Wry>,
            crate::time_tracker::get_clockodo_booking_pickers::<tauri::Wry>,
            crate::time_tracker::get_customer_booking_preferences::<tauri::Wry>,
            crate::time_tracker::set_customer_booking_project_default::<tauri::Wry>,
            crate::time_tracker::clear_customer_booking_project_default::<tauri::Wry>,
            crate::time_tracker::set_customer_booking_service_default::<tauri::Wry>,
            crate::time_tracker::clear_customer_booking_service_default::<tauri::Wry>,
            crate::time_tracker::set_customer_hidden_from_picker::<tauri::Wry>,
            crate::time_tracker::get_time_customer_colors::<tauri::Wry>,
            crate::time_tracker::set_time_customer_color::<tauri::Wry>,
            crate::time_tracker::get_tracking_suggestion::<tauri::Wry>,
            crate::time_tracker::get_last_used_choice::<tauri::Wry>,
            crate::time_tracker::book_tracking::<tauri::Wry>,
            crate::time_tracker::update_time_entry::<tauri::Wry>,
            crate::time_tracker::delete_time_entry::<tauri::Wry>,
            crate::time_tracker::book_absence::<tauri::Wry>,
            crate::meeting::join_meeting::<tauri::Wry>,
            crate::meeting::copy_meeting::<tauri::Wry>,
            crate::reminders::get_due_reminders,
            crate::reminders::get_reminder_sound,
            crate::reminders::set_reminder_sound,
            crate::reminders::startup_reminders_ready,
            crate::reminders::snooze_reminder,
            crate::reminders::summary_reminders,
            crate::reminders::recent_reminders,
            crate::reminders::dismiss_reminder,
            crate::language::get_language,
            crate::language::set_language::<tauri::Wry>,
            crate::spell::check_spelling,
            crate::spell::spell_model_enabled,
            crate::spell::import_known_words,
            crate::autostart::get_autostart::<tauri::Wry>,
            crate::autostart::set_autostart::<tauri::Wry>,
            crate::import::preview_ics_import,
            crate::import::import_ics::<tauri::Wry>,
            crate::import::take_opened_ics,
            crate::identity::get_app_version,
            crate::update::can_auto_update,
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
    use specta_typescript::Typescript;

    /// Writes the bindings; CI runs it and fails on a diff. Ignored by
    /// default because it rewrites a source file.
    #[test]
    #[ignore = "writes src/bindings.ts; run by the binding drift check"]
    fn export_typescript() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/bindings.ts");
        super::builder()
            .export(
                Typescript::default()
                    .header("// Copyright 2026 hrzlgnm\n// SPDX-License-Identifier: MIT\n"),
                path,
            )
            .expect("the bindings export");
    }
}
