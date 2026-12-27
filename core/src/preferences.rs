// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Local display preferences (#434): Calendar colour, visibility, Disabled
//! and Display name, Category colours, the Default Reminder, a Read-only
//! Calendar's own Reminders and the default Calendar. They live in the local
//! store and are never written back to a server; the contract keeps the
//! DTOs and the command entry functions.

use crate::{
    contract::{ApiError, CategoryColorView, ErrorKind, LanguagePreference},
    ical::CalendarReminder,
    store::{CalendarId, Store, StoredCalendar},
};

/// The one colour validator for Calendar and Category colours: an opaque
/// `#rrggbb` hex value, case-insensitive, normalized to lowercase before it
/// is stored. The preset palette is only a UI convenience, not a limit.
pub(crate) fn normalized_color(color: &str) -> Option<String> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_lowercase()))
}

/// The validation error both colour commands share.
pub(crate) fn invalid_color() -> ApiError {
    ApiError::validation("a colour is one opaque hex value like #6e56cf")
}

/// Sets a Calendar's stored colour (the user picked it in the legend).
/// Colour is a local display preference: a read-only Calendar may be
/// recoloured, but a gone Calendar's colour can't change.
pub fn set_calendar_color(store: &Store, calendar_id: i64, color: &str) -> Result<(), ApiError> {
    let color = normalized_color(color).ok_or_else(invalid_color)?;
    let calendar = live_calendar(store, calendar_id)?;
    store.set_calendar_color(calendar.id, &color)?;
    Ok(())
}

/// Every configured Category colour, as Accounts and the week view read it.
pub fn get_category_colors(store: &Store) -> Result<Vec<CategoryColorView>, ApiError> {
    Ok(store
        .category_colors()?
        .into_iter()
        .map(|(name, color)| CategoryColorView { name, color })
        .collect())
}

/// Distinct Categories on stored Events, sorted case-insensitively.
pub fn list_known_categories(store: &Store) -> Result<Vec<String>, ApiError> {
    Ok(store.known_categories()?)
}

/// Sets a Category's local display colour, or clears it with `None`. The
/// colour never reaches the server: it is a display preference only.
pub fn set_category_color(
    store: &Store,
    name: &str,
    color: Option<String>,
) -> Result<(), ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ApiError::validation("a Category needs a name"));
    }
    match color {
        Some(color) => {
            let color = normalized_color(&color).ok_or_else(invalid_color)?;
            store.set_category_color(name, &color)?;
        }
        None => {
            store.clear_category_color(name)?;
        }
    }
    Ok(())
}

/// Hides a Calendar from the week view, or shows it again. Visibility is
/// view-only: sync, Reminders, search and the explicit Calendar pickers
/// ignore it; only the default Calendar for a new Event skips hidden ones.
/// A read-only Calendar may be hidden; a gone one can't change.
pub fn set_calendar_hidden(store: &Store, calendar_id: i64, hidden: bool) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    store.set_calendar_hidden(calendar.id, hidden)?;
    Ok(())
}

/// Switches a Calendar off (dormant) or back on. Independent of hidden;
/// a gone Calendar has no toggle.
pub fn set_calendar_disabled(
    store: &Store,
    calendar_id: i64,
    disabled: bool,
) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    store.set_calendar_disabled(calendar.id, disabled)?;
    Ok(())
}

/// Sets the local Display name shown instead of the server name. Trimmed;
/// empty clears the override. Stored beside colour/hidden, never written
/// to the server, and allowed on Disabled and Read-only Calendars.
pub fn set_calendar_display_name(
    store: &Store,
    calendar_id: i64,
    display_name: &str,
) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    let name = display_name.trim();
    store.set_calendar_display_name(calendar.id, (!name.is_empty()).then_some(name))?;
    Ok(())
}

/// Sets the Reminder offset new Events in a Calendar start with (#290), in
/// minutes before the start; `None` clears it. A local preference, never
/// written to the server, and allowed on Disabled and Read-only Calendars
/// but not on a Subscription's. The offset may lie within 366 days of the
/// start, either side.
pub fn set_calendar_default_reminder(
    store: &Store,
    calendar_id: i64,
    default_reminder: Option<i64>,
) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    no_subscription(&calendar, "given a Default Reminder")?;
    if let Some(minutes) = default_reminder
        && !(-MAX_REMINDER_MINUTES..=MAX_REMINDER_MINUTES).contains(&minutes)
    {
        return Err(ApiError::validation(
            "a Default Reminder must be within 366 days of the start",
        ));
    }
    store.set_calendar_default_reminder(calendar.id, default_reminder)?;
    Ok(())
}

/// Sets a Read-only Calendar's own Reminders (#375), in minutes before the
/// start for timed Events and relative to an All-day Occurrence's midnight
/// for All-day ones; `None` turns one off, and `silenced` drops the source's
/// own Reminders from the plan. Kept on this machine, never written to the
/// source, so the read-only invariant of ADR 0017 holds. Refused on a
/// writable Calendar, where the Default Reminder is the setting instead.
pub fn set_calendar_reminder(
    store: &Store,
    calendar_id: i64,
    timed: Option<i64>,
    all_day: Option<i64>,
    silenced: bool,
) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    if !calendar.read_only {
        return Err(ApiError::validation(format!(
            "{} is writable, so it has a Default Reminder instead of a Calendar Reminder",
            calendar.effective_name()
        )));
    }
    for minutes in [timed, all_day].into_iter().flatten() {
        if !(-MAX_REMINDER_MINUTES..=MAX_REMINDER_MINUTES).contains(&minutes) {
            return Err(ApiError::validation(
                "a Calendar Reminder must be within 366 days of the start",
            ));
        }
    }
    store.set_calendar_reminder(
        calendar.id,
        CalendarReminder {
            timed,
            all_day,
            silenced,
        },
    )?;
    Ok(())
}

/// The furthest a Default Reminder may sit from an Occurrence's start:
/// the span the app plans and quick-creates over, 366 days.
const MAX_REMINDER_MINUTES: i64 = 366 * 24 * 60;

/// Marks one Calendar as the default for new Events (#238), replacing any
/// previous one. A local preference for the whole installation, never
/// written to the server; a gone Calendar can't become the default.
pub fn set_calendar_default(store: &Store, calendar_id: i64) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    no_subscription(&calendar, "the default for new Events")?;
    store.set_calendar_default(calendar.id)?;
    Ok(())
}

/// Whether Reminder notifications should ask the desktop for a sound
/// (#554): on unless the user turned it off.
pub fn get_reminder_sound(store: &Store) -> Result<bool, ApiError> {
    Ok(store.reminder_sound()?)
}

/// Turns the sound Reminder notifications ask for on or off (#554): a local
/// preference of this installation, never written to a server.
pub fn set_reminder_sound(store: &Store, enabled: bool) -> Result<(), ApiError> {
    store.set_reminder_sound(enabled)?;
    Ok(())
}

/// The interface's language preference (#750): System unless the user chose
/// one, and for a stored value this tca does not know.
pub fn get_language(store: &Store) -> Result<LanguagePreference, ApiError> {
    Ok(store
        .language()?
        .and_then(|stored| LanguagePreference::from_stored(&stored))
        .unwrap_or_default())
}

/// Chooses the interface's language (#750): a local preference of this
/// installation, never written to a server.
pub fn set_language(store: &Store, preference: LanguagePreference) -> Result<(), ApiError> {
    store.set_language(preference.as_stored())?;
    Ok(())
}

/// Refuses a preference that only matters for new Events on a
/// Subscription's Calendar, where no Event can ever be created.
fn no_subscription(calendar: &StoredCalendar, what: &str) -> Result<(), ApiError> {
    if calendar.subscription.is_some() {
        Err(ApiError::new(
            ErrorKind::ReadOnly,
            format!(
                "{} is a read-only Subscription and can't be {what}",
                calendar.effective_name()
            ),
        ))
    } else {
        Ok(())
    }
}

/// A Calendar whose display preferences may change: one that exists and
/// is not gone from the server.
fn live_calendar(store: &Store, calendar_id: i64) -> Result<StoredCalendar, ApiError> {
    let calendar = CalendarId::from_raw(calendar_id);
    let stored = store
        .calendar(calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    if stored.gone {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            format!(
                "{} is gone from the server and can't be changed",
                stored.effective_name()
            ),
        ));
    }
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewAccount;

    fn fixture() -> (tempfile::TempDir, Store, CalendarId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let cal = store
            .add_calendar(account, "/dav/calendars/me/work/", "Work")
            .unwrap();
        (dir, store, cal)
    }

    #[test]
    fn a_colour_is_an_opaque_hex_value_normalized_to_lowercase() {
        assert_eq!(normalized_color("#6E56CF").as_deref(), Some("#6e56cf"));
        for bad in ["", "6e56cf", "#12345", "#1234567", "#gggggg", "#12345z"] {
            assert_eq!(normalized_color(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_gone_calendar_cannot_change_its_preferences() {
        let (_dir, mut store, cal) = fixture();
        store.mark_calendar_gone(cal).unwrap();
        let err = set_calendar_color(&store, cal.raw(), "#123456").unwrap_err();
        assert_eq!(err.kind, ErrorKind::ReadOnly);
        assert!(err.message.contains("gone"), "{err}");
    }

    #[test]
    fn a_default_reminder_is_range_checked() {
        let (_dir, store, cal) = fixture();
        let err = set_calendar_default_reminder(&store, cal.raw(), Some(MAX_REMINDER_MINUTES + 1))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
        set_calendar_default_reminder(&store, cal.raw(), Some(MAX_REMINDER_MINUTES)).unwrap();
        set_calendar_default_reminder(&store, cal.raw(), Some(-MAX_REMINDER_MINUTES)).unwrap();
        set_calendar_default_reminder(&store, cal.raw(), None).unwrap();
    }

    #[test]
    fn a_writable_calendar_has_no_calendar_reminder() {
        let (_dir, store, cal) = fixture();
        let err = set_calendar_reminder(&store, cal.raw(), Some(10), None, false).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
        assert!(err.message.contains("writable"), "{err}");
    }
}
