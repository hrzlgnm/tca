// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The core ↔ UI contract (ADR 0007, issue #34), asserted on the JSON the
//! UI receives: shapes are the contract, so they are what is checked.

use serde_json::{Value, json};
use tca_core::{
    account::set_alias_addresses,
    attendees::{AttendeeInput, AttendeesEdit},
    contract::{
        self, ApiError, CalendarRangeQuery, ErrorField, ErrorKind, EventFields, MutationResult,
        NewEvent, OccurrenceId, Scope,
    },
    ical::{
        AttendeeRole, EventClass, EventTransparency, Recurrence, RecurrenceChange, RecurrenceEnd,
        RecurrenceFrequency, RepeatSummary,
    },
    pending,
    store::{CalendarId, NewAccount, Store, SubscriptionKind, Target},
    tracking::{
        store::StoredTimeEntry,
        views::{self, TimeTrackingRangeQuery},
    },
};

const STANDUP_HREF: &str = "/dav/calendars/me/work/standup.ics";
const SERIES_HREF: &str = "/dav/calendars/me/work/weekly.ics";
const INVITE_HREF: &str = "/dav/calendars/me/work/invite.ics";

/// Values the one colour validator refuses: no opaque `#rrggbb` hex.
const INVALID_COLORS: [&str; 7] = [
    "",
    "a1b2c3",
    "#12345",
    "#1234567",
    "#gggggg",
    "#12345z",
    "#a1b2c3d4",
];

/// A one-off Event in Berlin time: Dec 14, 09:00–09:15 CET.
const STANDUP: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=Europe/Berlin:20261214T090000\r\n\
DTEND;TZID=Europe/Berlin:20261214T091500\r\n\
SUMMARY:Standup\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

/// A weekly UTC Series from Dec 15, its Dec 22 Occurrence moved an hour.
const SERIES: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:weekly@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\n\
DTEND:20261215T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=4\r\n\
SUMMARY:Weekly\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:weekly@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\n\
DTSTART:20261222T110000Z\r\n\
DTEND:20261222T120000Z\r\n\
SUMMARY:Weekly (moved)\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

/// A resource that no longer repeats: a Primary plus the Override its
/// former rule left behind, both showing as cards of their own.
const RETAINED: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:retained@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\n\
DTEND:20261215T110000Z\r\n\
SUMMARY:Former series\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:retained@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\n\
DTSTART:20261222T113000Z\r\n\
DTEND:20261222T123000Z\r\n\
SUMMARY:Retained override\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

/// An Invitation from someone else to `me@example.org`, still unanswered,
/// in New York time.
const INVITE: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:invite@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=America/New_York:20261216T090000\r\n\
DTEND;TZID=America/New_York:20261216T100000\r\n\
SUMMARY:Planning\r\n\
ORGANIZER;CN=Chair:mailto:chair@example.org\r\n\
ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\n\
ATTENDEE;PARTSTAT=ACCEPTED;SCHEDULE-STATUS=2.0:mailto:other@example.org\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

/// An All-day Event on Dec 17.
const ALL_DAY: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:allday@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART;VALUE=DATE:20261217\r\n\
DTEND;VALUE=DATE:20261218\r\n\
SUMMARY:Offsite\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    cal: CalendarId,
    account: tca_core::store::AccountId,
}

fn fixture() -> Fixture {
    // The address typed at setup becomes the Account's email address, as it
    // does in the app: that is where an Invitation finds the user.
    fixture_for_address("me@example.org")
}

fn fixture_for_address(email_address: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me@example.org".into(),
            email_address: email_address.into(),
        })
        .unwrap();
    let cal = store
        .add_calendar(account, "/dav/calendars/me/work/", "Work")
        .unwrap();
    for (href, raw) in [
        (STANDUP_HREF, STANDUP),
        (SERIES_HREF, SERIES),
        (INVITE_HREF, INVITE),
        ("/dav/calendars/me/work/allday.ics", ALL_DAY),
    ] {
        store
            .record_server_copy(cal, href, Some("\"1\""), raw.as_bytes())
            .unwrap();
    }
    Fixture {
        _dir: dir,
        store,
        cal,
        account,
    }
}

fn week(cal: CalendarId, zone: &str) -> CalendarRangeQuery {
    CalendarRangeQuery {
        from_date: "2026-12-14".into(),
        to_date: "2026-12-20".into(),
        calendar_ids: vec![cal.raw()],
        display_zone: zone.into(),
    }
}

#[test]
fn due_reminders_include_pending_edits_and_hidden_calendars_but_skip_cancelled_events() {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\n\
    VERSION:2.0\r\n\
    PRODID:-//tca//tests//EN\r\n\
    BEGIN:VEVENT\r\n\
    UID:reminder@tca\r\n\
    DTSTAMP:20261201T000000Z\r\n\
    DTSTART:20261214T100000Z\r\n\
    DTEND:20261214T110000Z\r\n\
    SUMMARY:Planning\r\n\
    BEGIN:VALARM\r\n\
    ACTION:DISPLAY\r\n\
    DESCRIPTION:Reminder\r\n\
    TRIGGER:-PT10M\r\n\
    END:VALARM\r\n\
    END:VEVENT\r\n\
    END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/reminder.ics",
            Some("\"2\""),
            raw.as_bytes(),
        )
        .unwrap();

    let view = contract::get_due_reminders(
        &f.store,
        "2026-12-14T09:49:59Z",
        "2026-12-14T09:50:01Z",
        "UTC",
    )
    .unwrap();

    assert_eq!(view.len(), 1);
    assert_eq!(view[0].title, "Planning");
    assert_eq!(view[0].calendar_id, f.cal.raw());
    assert_eq!(view[0].uid, "reminder@tca");

    // Hiding the Calendar only clears it from the week; it still reminds.
    contract::set_calendar_hidden(&f.store, f.cal.raw(), true).unwrap();
    let hidden = contract::get_due_reminders(
        &f.store,
        "2026-12-14T09:49:59Z",
        "2026-12-14T09:50:01Z",
        "UTC",
    )
    .unwrap();
    assert_eq!(hidden.len(), 1);

    contract::snooze_reminder(
        &f.store,
        f.cal.raw(),
        "reminder@tca",
        None,
        "2026-12-14T09:50:00Z",
        "2026-12-14T09:55:00Z",
    )
    .unwrap();
    let view = contract::get_due_reminders(
        &f.store,
        "2026-12-14T09:49:59Z",
        "2026-12-14T09:50:01Z",
        "UTC",
    )
    .unwrap();
    assert!(view.is_empty());
}

fn reminder_fixture() -> Fixture {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\n\
    VERSION:2.0\r\n\
    PRODID:-//tca//tests//EN\r\n\
    BEGIN:VEVENT\r\n\
    UID:reminder@tca\r\n\
    DTSTAMP:20261201T000000Z\r\n\
    DTSTART:20261214T100000Z\r\n\
    DTEND:20261214T110000Z\r\n\
    SUMMARY:Planning\r\n\
    BEGIN:VALARM\r\n\
    ACTION:DISPLAY\r\n\
    DESCRIPTION:Reminder\r\n\
    TRIGGER:-PT10M\r\n\
    END:VALARM\r\n\
    END:VEVENT\r\n\
    END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/reminder.ics",
            Some("\"2\""),
            raw.as_bytes(),
        )
        .unwrap();
    f
}

fn recorded_action(
    f: &Fixture,
    trigger_at: jiff::Timestamp,
) -> tca_core::store::StoredReminderAction {
    f.store
        .reminder_action(f.cal, "reminder@tca", "", trigger_at.as_second())
        .unwrap()
        .expect("an action is recorded")
}

#[test]
fn settling_a_plan_keeps_only_decisions_newer_than_its_snapshot() {
    let trigger = "2026-12-14T09:50:00Z";
    let until_text = "2026-12-14T09:55:00Z";
    let trigger_at: jiff::Timestamp = trigger.parse().unwrap();
    let until: jiff::Timestamp = until_text.parse().unwrap();

    // The plan delivered the stored Snooze: it is settled, so the next
    // catch-up does not show it again.
    let f = reminder_fixture();
    contract::snooze_reminder(
        &f.store,
        f.cal.raw(),
        "reminder@tca",
        None,
        trigger,
        until_text,
    )
    .unwrap();
    let source = contract::ReminderSource::read(
        &f.store,
        "2026-12-14T09:54:59Z",
        "2026-12-14T09:55:01Z",
        "UTC",
    )
    .unwrap();
    let planned = source.due().unwrap();
    assert_eq!(planned.len(), 1);
    let delivered = source.delivered_snooze(&planned[0]);
    assert_eq!(delivered, Some(until.as_second()));
    contract::mark_reminder_fired(
        &f.store,
        f.cal.raw(),
        "reminder@tca",
        None,
        &planned[0].trigger_at,
        delivered,
    )
    .unwrap();
    assert_eq!(recorded_action(&f, trigger_at).action, "fired");
    assert!(
        contract::get_due_reminders(
            &f.store,
            "2026-12-14T09:54:59Z",
            "2026-12-14T09:55:01Z",
            "UTC",
        )
        .unwrap()
        .is_empty()
    );

    // A Snooze recorded after the plan read the store is newer: kept.
    let f = reminder_fixture();
    let _source = contract::ReminderSource::read(
        &f.store,
        "2026-12-14T09:54:59Z",
        "2026-12-14T09:55:01Z",
        "UTC",
    )
    .unwrap();
    contract::snooze_reminder(
        &f.store,
        f.cal.raw(),
        "reminder@tca",
        None,
        trigger,
        until_text,
    )
    .unwrap();
    contract::mark_reminder_fired(&f.store, f.cal.raw(), "reminder@tca", None, trigger, None)
        .unwrap();
    assert_eq!(recorded_action(&f, trigger_at).action, "snooze");

    // A Dismiss recorded after the plan read the store is newer: kept.
    let f = reminder_fixture();
    let _source = contract::ReminderSource::read(
        &f.store,
        "2026-12-14T09:54:59Z",
        "2026-12-14T09:55:01Z",
        "UTC",
    )
    .unwrap();
    contract::dismiss_reminder(&f.store, f.cal.raw(), "reminder@tca", None, trigger).unwrap();
    contract::mark_reminder_fired(&f.store, f.cal.raw(), "reminder@tca", None, trigger, None)
        .unwrap();
    assert_eq!(recorded_action(&f, trigger_at).action, "dismiss");
}

#[test]
fn a_reminder_recorded_as_shown_is_due_again_once_its_record_is_undone() {
    let f = reminder_fixture();
    let (from, to) = ("2026-12-14T09:49:59Z", "2026-12-14T09:50:01Z");
    let source = contract::ReminderSource::read(&f.store, from, to, "UTC").unwrap();
    let planned = source.due().unwrap();
    assert_eq!(planned.len(), 1);

    // Recorded before its notification shows, so a crash right after the
    // show still finds it recorded.
    let settled = source.settle(&f.store, &planned[0]).unwrap();
    assert!(
        contract::get_due_reminders(&f.store, from, to, "UTC")
            .unwrap()
            .is_empty()
    );

    // The notification failed to show: the next plan retries it.
    settled.undo(&f.store).unwrap();
    let retried = contract::get_due_reminders(&f.store, from, to, "UTC").unwrap();
    assert_eq!(retried.len(), 1);
    assert_eq!(retried[0].uid, "reminder@tca");
}

#[test]
fn undoing_a_settled_snooze_brings_it_back_but_keeps_a_newer_decision() {
    let trigger = "2026-12-14T09:50:00Z";
    let trigger_at: jiff::Timestamp = trigger.parse().unwrap();
    let (from, to) = ("2026-12-14T09:54:59Z", "2026-12-14T09:55:01Z");
    let snoozed = |f: &Fixture, until: &str| {
        contract::snooze_reminder(&f.store, f.cal.raw(), "reminder@tca", None, trigger, until)
            .unwrap();
    };
    let settle = |f: &Fixture| {
        let source = contract::ReminderSource::read(&f.store, from, to, "UTC").unwrap();
        let planned = source.due().unwrap();
        assert_eq!(planned.len(), 1);
        source.settle(&f.store, &planned[0]).unwrap()
    };

    // The delivered Snooze is due again at its deadline.
    let f = reminder_fixture();
    snoozed(&f, "2026-12-14T09:55:00Z");
    settle(&f).undo(&f.store).unwrap();
    assert_eq!(recorded_action(&f, trigger_at).action, "snooze");
    assert_eq!(
        contract::get_due_reminders(&f.store, from, to, "UTC")
            .unwrap()
            .len(),
        1
    );

    // Snoozed again from the notification between settle and undo: kept.
    let f = reminder_fixture();
    snoozed(&f, "2026-12-14T09:55:00Z");
    let settled = settle(&f);
    snoozed(&f, "2026-12-14T10:00:00Z");
    settled.undo(&f.store).unwrap();
    let action = recorded_action(&f, trigger_at);
    assert_eq!(action.action, "snooze");
    assert_eq!(
        action.snooze_until,
        Some(
            "2026-12-14T10:00:00Z"
                .parse::<jiff::Timestamp>()
                .unwrap()
                .as_second()
        )
    );

    // Dismissed between settle and undo: kept.
    let f = reminder_fixture();
    snoozed(&f, "2026-12-14T09:55:00Z");
    let settled = settle(&f);
    contract::dismiss_reminder(&f.store, f.cal.raw(), "reminder@tca", None, trigger).unwrap();
    settled.undo(&f.store).unwrap();
    assert_eq!(recorded_action(&f, trigger_at).action, "dismiss");
}

fn upcoming(f: &Fixture, from: &str, to: &str) -> Option<String> {
    let source = contract::ReminderSource::read(&f.store, from, to, "UTC").unwrap();
    source
        .upcoming(from.parse().unwrap(), to.parse().unwrap())
        .unwrap()
        .map(|at| at.to_string())
}

#[test]
fn look_ahead_reports_the_next_reminder_and_skips_settled_disabled_or_cancelled_ones() {
    let f = reminder_fixture();
    // The VALARM fires 10 minutes before the 10:00 Event: a look-ahead
    // window containing the trigger second finds it.
    assert_eq!(
        upcoming(&f, "2026-12-14T09:49:59Z", "2026-12-14T09:50:15Z"),
        Some("2026-12-14T09:50:00Z".into())
    );

    // A Snooze moves the upcoming instant to its deadline.
    contract::snooze_reminder(
        &f.store,
        f.cal.raw(),
        "reminder@tca",
        None,
        "2026-12-14T09:50:00Z",
        "2026-12-14T09:55:00Z",
    )
    .unwrap();
    assert_eq!(
        upcoming(&f, "2026-12-14T09:54:59Z", "2026-12-14T09:55:15Z"),
        Some("2026-12-14T09:55:00Z".into())
    );

    // Once fired, it is no longer upcoming.
    let until: jiff::Timestamp = "2026-12-14T09:55:00Z".parse().unwrap();
    contract::mark_reminder_fired(
        &f.store,
        f.cal.raw(),
        "reminder@tca",
        None,
        "2026-12-14T09:50:00Z",
        Some(until.as_second()),
    )
    .unwrap();
    assert_eq!(
        upcoming(&f, "2026-12-14T09:54:59Z", "2026-12-14T09:55:15Z"),
        None
    );

    // A Dismiss skips it too.
    let f = reminder_fixture();
    contract::dismiss_reminder(
        &f.store,
        f.cal.raw(),
        "reminder@tca",
        None,
        "2026-12-14T09:50:00Z",
    )
    .unwrap();
    assert_eq!(
        upcoming(&f, "2026-12-14T09:49:59Z", "2026-12-14T09:50:15Z"),
        None
    );

    // Hidden is view-only (ADR 0007): a hidden Calendar still reminds.
    let f = reminder_fixture();
    contract::set_calendar_hidden(&f.store, f.cal.raw(), true).unwrap();
    assert!(upcoming(&f, "2026-12-14T09:49:59Z", "2026-12-14T09:50:15Z").is_some());

    // A Disabled Calendar is dormant (ADR 0010): skipped.
    let f = reminder_fixture();
    contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap();
    assert_eq!(
        upcoming(&f, "2026-12-14T09:49:59Z", "2026-12-14T09:50:15Z"),
        None
    );

    // A cancelled Occurrence is skipped.
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\n\
    VERSION:2.0\r\n\
    PRODID:-//tca//tests//EN\r\n\
    BEGIN:VEVENT\r\n\
    UID:series@tca\r\n\
    DTSTAMP:20261201T000000Z\r\n\
    DTSTART:20261214T100000Z\r\n\
    DTEND:20261214T110000Z\r\n\
    RRULE:FREQ=WEEKLY;COUNT=2\r\n\
    SUMMARY:Series\r\n\
    BEGIN:VALARM\r\n\
    ACTION:DISPLAY\r\n\
    DESCRIPTION:Reminder\r\n\
    TRIGGER:-PT10M\r\n\
    END:VALARM\r\n\
    END:VEVENT\r\n\
    BEGIN:VEVENT\r\n\
    UID:series@tca\r\n\
    DTSTAMP:20261201T000000Z\r\n\
    RECURRENCE-ID:20261221T100000Z\r\n\
    DTSTART:20261221T100000Z\r\n\
    DTEND:20261221T110000Z\r\n\
    SUMMARY:Series\r\n\
    STATUS:CANCELLED\r\n\
    END:VEVENT\r\n\
    END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/series.ics",
            Some("\"3\""),
            raw.as_bytes(),
        )
        .unwrap();
    // The live Occurrence still has its Reminder...
    assert_eq!(
        upcoming(&f, "2026-12-14T09:49:59Z", "2026-12-14T09:50:15Z"),
        Some("2026-12-14T09:50:00Z".into())
    );
    // ...and the cancelled one has none.
    assert_eq!(
        upcoming(&f, "2026-12-21T09:49:59Z", "2026-12-21T09:50:15Z"),
        None
    );
}

#[test]
fn look_ahead_reports_the_earliest_of_several_reminders() {
    let f = fixture();
    for (href, trigger) in [
        ("/dav/calendars/me/work/later.ics", "-PT5M"),
        ("/dav/calendars/me/work/sooner.ics", "-PT10M"),
    ] {
        let raw = format!(
            "BEGIN:VCALENDAR\r\n\
            VERSION:2.0\r\n\
            PRODID:-//tca//tests//EN\r\n\
            BEGIN:VEVENT\r\n\
            UID:{href}@tca\r\n\
            DTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\n\
            DTEND:20261214T110000Z\r\n\
            SUMMARY:Planning\r\n\
            BEGIN:VALARM\r\n\
            ACTION:DISPLAY\r\n\
            DESCRIPTION:Reminder\r\n\
            TRIGGER:{trigger}\r\n\
            END:VALARM\r\n\
            END:VEVENT\r\n\
            END:VCALENDAR\r\n"
        );
        f.store
            .record_server_copy(f.cal, href, Some("\"2\""), raw.as_bytes())
            .unwrap();
    }
    // Both are in the window (09:50 and 09:55): the earliest wins.
    assert_eq!(
        upcoming(&f, "2026-12-14T09:49:59Z", "2026-12-14T09:55:15Z"),
        Some("2026-12-14T09:50:00Z".into())
    );
}

#[test]
fn look_ahead_still_wakes_for_a_trigger_whose_event_ends_soon_after_it() {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\n\
    VERSION:2.0\r\n\
    PRODID:-//tca//tests//EN\r\n\
    BEGIN:VEVENT\r\n\
    UID:short@tca\r\n\
    DTSTAMP:20261201T000000Z\r\n\
    DTSTART:20261214T100000Z\r\n\
    DTEND:20261214T100005Z\r\n\
    SUMMARY:Short\r\n\
    BEGIN:VALARM\r\n\
    ACTION:DISPLAY\r\n\
    DESCRIPTION:Reminder\r\n\
    TRIGGER:PT0S\r\n\
    END:VALARM\r\n\
    END:VEVENT\r\n\
    END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/short.ics",
            Some("\"2\""),
            raw.as_bytes(),
        )
        .unwrap();
    // The Event ends 5 s after its trigger, inside the look-ahead: the
    // trigger is still upcoming, because it would be delivered at 10:00:00.
    assert_eq!(
        upcoming(&f, "2026-12-14T09:59:59Z", "2026-12-14T10:00:15Z"),
        Some("2026-12-14T10:00:00Z".into())
    );
}

#[test]
fn look_ahead_skips_a_trigger_after_its_event_ended() {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\n\
    VERSION:2.0\r\n\
    PRODID:-//tca//tests//EN\r\n\
    BEGIN:VEVENT\r\n\
    UID:overrun@tca\r\n\
    DTSTAMP:20261201T000000Z\r\n\
    DTSTART:20261214T100000Z\r\n\
    DTEND:20261214T100300Z\r\n\
    SUMMARY:Short\r\n\
    BEGIN:VALARM\r\n\
    ACTION:DISPLAY\r\n\
    DESCRIPTION:Reminder\r\n\
    TRIGGER:PT5M\r\n\
    END:VALARM\r\n\
    END:VEVENT\r\n\
    END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/overrun.ics",
            Some("\"2\""),
            raw.as_bytes(),
        )
        .unwrap();
    // The trigger at 10:05 is past the Event's 10:03 end: delivery would
    // drop it, so the planner must not wake for it.
    assert_eq!(
        upcoming(&f, "2026-12-14T10:02:59Z", "2026-12-14T10:05:15Z"),
        None
    );
}

#[test]
fn a_woken_window_still_plans_a_trigger_whose_event_ends_in_its_second() {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\n\
    VERSION:2.0\r\n\
    PRODID:-//tca//tests//EN\r\n\
    BEGIN:VEVENT\r\n\
    UID:ending@tca\r\n\
    DTSTAMP:20261201T000000Z\r\n\
    DTSTART:20261214T100000Z\r\n\
    DTEND:20261214T100001Z\r\n\
    SUMMARY:Ending\r\n\
    BEGIN:VALARM\r\n\
    ACTION:DISPLAY\r\n\
    DESCRIPTION:Reminder\r\n\
    TRIGGER:PT0S\r\n\
    END:VALARM\r\n\
    END:VEVENT\r\n\
    END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/ending.ics",
            Some("\"2\""),
            raw.as_bytes(),
        )
        .unwrap();
    let from: jiff::Timestamp = "2026-12-14T09:59:59Z".parse().unwrap();
    let to: jiff::Timestamp = "2026-12-14T10:00:01Z".parse().unwrap();
    let source = contract::ReminderSource::read(
        &f.store,
        "2026-12-14T09:59:59Z",
        "2026-12-14T10:00:01Z",
        "UTC",
    )
    .unwrap();
    // The extended delivery window alone treats the Event, ending at its
    // end, as over...
    assert!(source.due_in(from, to).unwrap().is_empty());
    // ...but the instant the planner woke still keeps the trigger second.
    let planned = source
        .due_in_ending_by(from, to, "2026-12-14T10:00:00Z".parse().unwrap())
        .unwrap();
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].trigger_at, "2026-12-14T10:00:00Z");
}

#[test]
fn a_snooze_deadline_at_the_window_end_suppresses_the_original_firing() {
    let f = reminder_fixture();
    // Snooze the 09:50 Reminder to 09:50:01, exactly the end of the window
    // that still contains its original trigger.
    contract::snooze_reminder(
        &f.store,
        f.cal.raw(),
        "reminder@tca",
        None,
        "2026-12-14T09:50:00Z",
        "2026-12-14T09:50:01Z",
    )
    .unwrap();
    let from: jiff::Timestamp = "2026-12-14T09:49:59Z".parse().unwrap();
    let to: jiff::Timestamp = "2026-12-14T09:50:01Z".parse().unwrap();
    let source = contract::ReminderSource::read(
        &f.store,
        "2026-12-14T09:49:59Z",
        "2026-12-14T09:50:01Z",
        "UTC",
    )
    .unwrap();
    // Neither the original firing (before its Snooze deadline)...
    assert!(source.due_in(from, to).unwrap().is_empty());
    // ...nor lost: the Snooze is delivered once the window reaches it.
    let from: jiff::Timestamp = "2026-12-14T09:50:01Z".parse().unwrap();
    let to: jiff::Timestamp = "2026-12-14T09:50:02Z".parse().unwrap();
    let source = contract::ReminderSource::read(
        &f.store,
        "2026-12-14T09:50:00Z",
        "2026-12-14T09:50:02Z",
        "UTC",
    )
    .unwrap();
    let planned = source.due_in(from, to).unwrap();
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].trigger_at, "2026-12-14T09:50:00Z");
}

#[test]
fn a_fractional_window_end_still_includes_its_second() {
    let f = reminder_fixture();
    // A non-trigger wake ends mid-second: the 09:50:00 trigger is before
    // 09:50:00.5 and must be planned, not left for the next tick.
    let from: jiff::Timestamp = "2026-12-14T09:49:59Z".parse().unwrap();
    let to: jiff::Timestamp = "2026-12-14T09:50:00.5Z".parse().unwrap();
    let source = contract::ReminderSource::read(
        &f.store,
        "2026-12-14T09:49:59Z",
        "2026-12-14T09:50:01Z",
        "UTC",
    )
    .unwrap();
    let planned = source.due_in(from, to).unwrap();
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].trigger_at, "2026-12-14T09:50:00Z");
}

#[test]
fn reminder_only_edits_are_refused_on_a_read_only_calendar() {
    let mut f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    let id = id(f.cal, "standup@tca", None);
    let err = contract::update_event(
        &mut f.store,
        &id,
        &EventFields {
            reminders: Some(vec![15, 60]),
            ..EventFields::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
}

fn json_of(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap()
}

#[test]
fn spelling_suggestions_are_camel_case_spans() {
    let suggestion = contract::SpellingSuggestion {
        start: 2,
        end: 5,
        replacement: "Haus".into(),
    };
    assert_eq!(
        json_of(suggestion),
        json!({"start": 2, "end": 5, "replacement": "Haus"})
    );
}

fn titles(range: &Value) -> Vec<&str> {
    range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|occurrence| occurrence["title"].as_str().unwrap())
        .collect()
}

fn id(cal: CalendarId, uid: &str, recurrence_id: Option<&str>) -> OccurrenceId {
    OccurrenceId {
        calendar_id: cal.raw(),
        uid: uid.into(),
        recurrence_id: recurrence_id.map(Into::into),
    }
}

#[test]
fn the_calendar_range_reads_a_week_in_time_order_with_zoned_times() {
    let f = fixture();
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());

    assert_eq!(
        titles(&range),
        vec!["Standup", "Weekly", "Planning", "Offsite"]
    );
    assert_eq!(
        range["occurrences"][0],
        json!({
            "id": {"calendarId": f.cal.raw(), "uid": "standup@tca", "recurrenceId": null},
            "title": "Standup",
            "description": null,
            "categories": [],
            "class": "public",
            "transparency": "busy",
            "allDay": false,
            "start": {
                "local": "2026-12-14T09:00:00",
                "zoneId": "Europe/Berlin",
                "instantUtc": "2026-12-14T08:00:00Z",
            },
            "end": {
                "local": "2026-12-14T09:15:00",
                "zoneId": "Europe/Berlin",
                "instantUtc": "2026-12-14T08:15:00Z",
            },
            "isSeries": false,
            "isFirst": false,
            "isOverride": false,
            "isInvitation": false,
            "foreignZone": false,
            "readOnly": false,
            "calendarReadOnly": false,
            "calendarDisabled": false,
            "declined": false,
            "cancelled": false,
            "unscheduled": false,
            "deliveryFailed": false,
            "changed": false,
            "pending": false,
            "conflict": false,
        })
    );
}

#[test]
fn series_occurrences_are_addressed_by_their_recurrence_identity() {
    let f = fixture();
    let mut query = week(f.cal, "Europe/Berlin");
    query.to_date = "2026-12-27".into();
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    let weekly: Vec<&Value> = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|occurrence| occurrence["id"]["uid"] == "weekly@tca")
        .collect();
    assert_eq!(weekly.len(), 2);
    assert_eq!(weekly[0]["id"]["recurrenceId"], "20261215T100000Z");
    assert_eq!(weekly[0]["isSeries"], true);
    assert_eq!(weekly[0]["isFirst"], true);
    assert_eq!(weekly[0]["isOverride"], false);
    assert_eq!(weekly[1]["id"]["recurrenceId"], "20261222T100000Z");
    assert_eq!(weekly[1]["isFirst"], false);
    assert_eq!(weekly[1]["title"], "Weekly (moved)");
    assert_eq!(weekly[1]["isOverride"], true);
    // UTC is how the Event was written, not a zone the user chose.
    assert_eq!(weekly[0]["start"]["zoneId"], "UTC");
    assert_eq!(weekly[0]["foreignZone"], false);
}

#[test]
fn all_day_times_are_plain_dates_and_the_end_is_exclusive() {
    let f = fixture();
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    let offsite = &range["occurrences"][3];
    assert_eq!(offsite["allDay"], true);
    assert_eq!(offsite["start"], "2026-12-17");
    assert_eq!(offsite["end"], "2026-12-18");
}

#[test]
fn an_invitation_is_read_only_and_marked_foreign_outside_its_zone() {
    let f = fixture();
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    let planning = &range["occurrences"][2];
    assert_eq!(planning["isInvitation"], true);
    assert_eq!(planning["readOnly"], true);
    assert_eq!(planning["foreignZone"], true);
    assert_eq!(planning["start"]["local"], "2026-12-16T09:00:00");
    assert_eq!(planning["start"]["zoneId"], "America/New_York");

    let at_home =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "America/New_York")).unwrap());
    let planning = at_home["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|occurrence| occurrence["title"] == "Planning")
        .unwrap();
    assert_eq!(planning["foreignZone"], false);
}

#[test]
fn the_range_is_bounded_by_dates_in_the_display_zone() {
    let f = fixture();
    // Standup is 08:00Z on Dec 14: Dec 14 in Berlin, Dec 13 in Honolulu…
    let mut query = week(f.cal, "Pacific/Honolulu");
    query.from_date = "2026-12-14".into();
    query.to_date = "2026-12-14".into();
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    assert!(!titles(&range).contains(&"Standup"));
    // …and the last day is inclusive.
    let mut query = week(f.cal, "Europe/Berlin");
    query.from_date = "2026-12-10".into();
    query.to_date = "2026-12-14".into();
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    assert_eq!(titles(&range), vec!["Standup"]);
}

#[test]
fn no_calendar_ids_means_no_occurrences() {
    let f = fixture();
    let mut query = week(f.cal, "Europe/Berlin");
    query.calendar_ids = vec![];
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    assert_eq!(range["occurrences"], json!([]));
}

#[test]
fn each_range_read_answers_only_for_its_own_domain() {
    let mut f = fixture();
    f.store
        .replace_time_entries(
            i64::MIN..i64::MAX,
            &[StoredTimeEntry {
                id: 900,
                since: "2026-12-14T08:00:00Z"
                    .parse::<jiff::Timestamp>()
                    .unwrap()
                    .as_second(),
                until: "2026-12-14T09:00:00Z"
                    .parse::<jiff::Timestamp>()
                    .unwrap()
                    .as_second(),
                customer: "Acme".into(),
                project: None,
                service: "Meetings".into(),
                text: None,
                billable: true,
                customer_id: None,
                project_id: None,
                subproject_id: None,
                service_id: None,
            }],
        )
        .unwrap();
    let query = week(f.cal, "Europe/Berlin");
    let calendar = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    let tracking = json_of(
        views::get_time_tracking_range(
            &f.store,
            &TimeTrackingRangeQuery {
                from_date: query.from_date,
                to_date: query.to_date,
                display_zone: query.display_zone,
            },
        )
        .unwrap(),
    );

    let keys =
        |range: &Value| -> Vec<String> { range.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(keys(&calendar), ["occurrences"]);
    assert_eq!(
        titles(&calendar),
        ["Standup", "Weekly", "Planning", "Offsite"]
    );
    assert_eq!(
        keys(&tracking),
        ["absences", "nonbusinessDays", "targets", "timeEntries"]
    );
    assert_eq!(tracking["timeEntries"][0]["id"], 900);
    assert_eq!(tracking["timeEntries"].as_array().unwrap().len(), 1);
}

#[test]
fn bad_range_queries_are_validation_errors() {
    let f = fixture();
    let cases = [
        ("2026-12-14", "2027-12-15", "Europe/Berlin"),
        ("2026-12-14", "2026-12-13", "Europe/Berlin"),
        ("14.12.2026", "2026-12-20", "Europe/Berlin"),
        ("2026-12-14", "2026-12-20", "Mars/Olympus_Mons"),
    ];
    for (from, to, zone) in cases {
        let mut query = week(f.cal, zone);
        query.from_date = from.into();
        query.to_date = to.into();
        let err = contract::get_calendar_range(&f.store, &query).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{from}..{to} in {zone}");
    }
    // A full leap year is the longest range.
    let mut query = week(f.cal, "Europe/Berlin");
    query.from_date = "2028-01-01".into();
    query.to_date = "2028-12-31".into();
    assert!(contract::get_calendar_range(&f.store, &query).is_ok());
}

#[test]
fn errors_cross_as_a_kind_and_a_message() {
    let f = fixture();
    let err = contract::get_occurrence(&f.store, &id(f.cal, "nope@tca", None), "UTC").unwrap_err();
    let err = json_of(err);
    assert_eq!(err["kind"], "notFound");
    assert!(err["message"].as_str().is_some_and(|text| !text.is_empty()));
}

#[test]
fn get_occurrence_details_an_invitation_with_its_attendees_and_reply_state() {
    let f = fixture();
    let detail = json_of(
        contract::get_occurrence(&f.store, &id(f.cal, "invite@tca", None), "Europe/Berlin")
            .unwrap(),
    );
    assert_eq!(detail["occurrence"]["title"], "Planning");
    assert_eq!(detail["calendarName"], "Work");
    assert_eq!(detail["originalZone"], "America/New_York");
    assert_eq!(
        detail["organizer"],
        json!({"email": "chair@example.org", "name": "Chair", "isMe": false})
    );
    assert_eq!(
        detail["attendees"],
        json!([
            {"email": "me@example.org", "name": "Me", "role": "required",
             "partstat": "needsAction", "delivery": null, "isMe": true},
            {"email": "other@example.org", "name": null, "role": "required",
             "partstat": "accepted", "delivery": "delivered", "isMe": false},
        ])
    );
    // Not answered yet: no Reply, so no Reply state.
    assert_eq!(detail["replyState"], Value::Null);
}

#[test]
fn a_queued_reply_reads_as_pending_until_it_is_sent() {
    let f = fixture();
    let target = Target {
        calendar: f.cal,
        href: INVITE_HREF.into(),
        recurrence_id: String::new(),
    };
    pending::queue_reply(
        &f.store,
        &target,
        "invite@tca",
        "mailto:me@example.org",
        "ACCEPTED",
    )
    .unwrap();
    let detail =
        json_of(contract::get_occurrence(&f.store, &id(f.cal, "invite@tca", None), "UTC").unwrap());
    assert_eq!(detail["replyState"], "pending");
    assert_eq!(detail["attendees"][0]["partstat"], "accepted");
    assert_eq!(detail["occurrence"]["pending"], true);
}

#[test]
fn a_stored_partstat_reads_as_sent_and_a_delivery_failure_as_failed() {
    let f = fixture();
    let answered = INVITE.replace(
        "ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:",
        "ATTENDEE;CN=Me;PARTSTAT=TENTATIVE:",
    );
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), answered.as_bytes())
        .unwrap();
    let detail =
        json_of(contract::get_occurrence(&f.store, &id(f.cal, "invite@tca", None), "UTC").unwrap());
    assert_eq!(detail["replyState"], "sent");
    assert_eq!(detail["occurrence"]["deliveryFailed"], false);

    // Still to come: once it is over, there is nothing left to repair.
    let failed = answered.replace(":20261216T", ":20991216T").replace(
        "ORGANIZER;CN=Chair:",
        "ORGANIZER;CN=Chair;SCHEDULE-STATUS=5.1:",
    );
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"3\""), failed.as_bytes())
        .unwrap();
    let detail =
        json_of(contract::get_occurrence(&f.store, &id(f.cal, "invite@tca", None), "UTC").unwrap());
    assert_eq!(detail["replyState"], "failed");
    assert_eq!(detail["occurrence"]["deliveryFailed"], true);
}

#[test]
fn an_undelivered_reply_is_no_problem_once_everything_it_answers_is_over() {
    let f = fixture();
    let event = |lines: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:visit@tca\r\nDTSTAMP:20200101T000000Z\r\n{lines}\r\n\
             SUMMARY:Visit\r\nORGANIZER;SCHEDULE-STATUS=3.7:mailto:chair@example.org\r\n\
             ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.org\r\nEND:VEVENT\r\n"
        )
    };
    let once = |day: &str| event(&format!("DTSTART:{day}T100000Z\r\nDTEND:{day}T110000Z"));
    let all_day = |day: &str| event(&format!("DTSTART;VALUE=DATE:{day}"));
    let weekly = |rule: &str| {
        event(&format!(
            "DTSTART:20200106T100000Z\r\nDTEND:20200106T110000Z\r\nRRULE:FREQ=WEEKLY{rule}"
        ))
    };
    let answered_alone = event(
        "RECURRENCE-ID:20200113T100000Z\r\nDTSTART:20200113T100000Z\r\nDTEND:20200113T110000Z",
    );
    let read = |components: &str, identity: Option<&str>| {
        let raw = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{components}END:VCALENDAR\r\n"
        );
        f.store
            .record_server_copy(
                f.cal,
                "/dav/calendars/me/work/visit.ics",
                None,
                raw.as_bytes(),
            )
            .unwrap();
        let detail = json_of(
            contract::get_occurrence(&f.store, &id(f.cal, "visit@tca", identity), "UTC").unwrap(),
        );
        (
            detail["replyState"].as_str().unwrap().to_owned(),
            detail["occurrence"]["deliveryFailed"] == true,
        )
    };
    let settled = ("undelivered".to_owned(), false);
    let failed = ("failed".to_owned(), true);
    let second = Some("20200113T100000Z");

    assert_eq!(read(&once("20200106"), None), settled);
    assert_eq!(read(&once("20990106"), None), failed);
    assert_eq!(read(&all_day("20200106"), None), settled);
    assert_eq!(read(&all_day("20990106"), None), failed);
    // The answer to a Series speaks for the Occurrences still to come.
    assert_eq!(read(&weekly(""), second), failed);
    assert_eq!(read(&weekly(";COUNT=3"), second), settled);
    // Unless the Occurrence has an answer of its own.
    let running = weekly("") + &answered_alone;
    assert_eq!(read(&running, second), settled);
    assert_eq!(read(&running, Some("20200120T100000Z")), failed);
    // Nor does the Series' answer speak for a later one that has its own.
    let next_month =
        (jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24 * 30)).strftime("%Y%m%d");
    let moved_ahead = event(&format!(
        "RECURRENCE-ID:20200120T100000Z\r\nDTSTART:{next_month}T100000Z\r\n\
         DTEND:{next_month}T110000Z"
    ));
    let finished = weekly(";COUNT=3") + &moved_ahead;
    assert_eq!(read(&finished, second), settled);
}

#[test]
fn a_failed_reply_to_a_past_event_is_retried_only_if_the_answer_is_missing() {
    for (reason, state) in [
        (pending::REPLY_NOT_RESENT, "undelivered"),
        (pending::REPLY_REFUSED, "failed"),
        (pending::REPLY_NOT_STORED, "failed"),
    ] {
        let mut f = fixture();
        f.store.set_account_scheduling(f.account, true).unwrap();
        let past = INVITE.replace(":20261216T", ":20201216T");
        f.store
            .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), past.as_bytes())
            .unwrap();
        let invite = id(f.cal, "invite@tca", None);
        contract::reply_event(
            &mut f.store,
            &invite,
            contract::Partstat::Accepted,
            Scope::All,
            "UTC",
        )
        .unwrap();
        let change = f.store.pending_changes().unwrap()[0].id;
        f.store.mark_conflict(change, reason).unwrap();
        let detail = json_of(contract::get_occurrence(&f.store, &invite, "UTC").unwrap());
        assert_eq!(detail["replyState"], state, "{reason}");
        assert_eq!(detail["failedReply"], change.raw(), "{reason}");
    }
}

#[test]
fn reply_supported_needs_scheduling_and_no_client_agent() {
    let mut f = fixture();
    let invite = id(f.cal, "invite@tca", None);
    let read = |store: &Store| {
        json_of(contract::get_occurrence(store, &invite, "UTC").unwrap())["replySupported"].clone()
    };
    // Nothing was probed for this Account yet: no scheduling, no Reply.
    assert_eq!(read(&f.store), false);
    f.store.set_account_scheduling(f.account, true).unwrap();
    assert_eq!(read(&f.store), true);

    // SCHEDULE-AGENT=CLIENT asks the client to deliver the Reply itself.
    let client = INVITE.replace(
        "ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:",
        "ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION;SCHEDULE-AGENT=CLIENT:",
    );
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), client.as_bytes())
        .unwrap();
    assert_eq!(read(&f.store), false);

    // An organizer who left scheduling to the client suppresses delivery too
    // (RFC 6638 §3.2.2.3).
    let organizer_client = INVITE.replace(
        "ORGANIZER;CN=Chair:",
        "ORGANIZER;CN=Chair;SCHEDULE-AGENT=NONE:",
    );
    f.store
        .record_server_copy(
            f.cal,
            INVITE_HREF,
            Some("\"3\""),
            organizer_client.as_bytes(),
        )
        .unwrap();
    assert_eq!(read(&f.store), false);
    let err = contract::reply_event(
        &mut f.store,
        &invite,
        contract::Partstat::Accepted,
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
}

#[test]
fn reply_event_queues_the_answer_and_shows_it_at_once() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let invite = id(f.cal, "invite@tca", None);
    let result = json_of(
        contract::reply_event(
            &mut f.store,
            &invite,
            contract::Partstat::Accepted,
            Scope::All,
            "UTC",
        )
        .unwrap(),
    );
    assert_eq!(result["upserted"][0]["title"], "Planning");
    let detail = json_of(contract::get_occurrence(&f.store, &invite, "UTC").unwrap());
    assert_eq!(detail["attendees"][0]["partstat"], "accepted");
    assert_eq!(detail["replyState"], "pending");
    // One Reply intent, amendable while it waits.
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "reply");

    // Changing the answer amends that one intent instead of queueing another.
    contract::reply_event(
        &mut f.store,
        &invite,
        contract::Partstat::Declined,
        Scope::All,
        "UTC",
    )
    .unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert!(changes[0].intent.to_string().contains("DECLINED"));
}

#[test]
fn reply_event_refuses_what_cannot_be_delivered() {
    let mut f = fixture();
    let invite = id(f.cal, "invite@tca", None);
    // No scheduling was probed: a local-only "Accepted" would deliver nothing.
    let err = contract::reply_event(
        &mut f.store,
        &invite,
        contract::Partstat::Accepted,
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);

    f.store.set_account_scheduling(f.account, true).unwrap();
    // An Event the user organizes is not theirs to answer.
    let own = id(f.cal, "standup@tca", None);
    let err = contract::reply_event(
        &mut f.store,
        &own,
        contract::Partstat::Accepted,
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    // Only an actual answer is a Reply.
    let err = contract::reply_event(
        &mut f.store,
        &invite,
        contract::Partstat::NeedsAction,
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(f.store.pending_changes().unwrap().is_empty());
}

#[test]
fn reply_event_this_one_answers_the_override_it_makes() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let source = INVITE.replace(
        "DTSTART;TZID=America/New_York:20261216T090000\r\n\
         DTEND;TZID=America/New_York:20261216T100000\r\n",
        "DTSTART;TZID=America/New_York:20261216T090000\r\n\
         DTEND;TZID=America/New_York:20261216T100000\r\n\
         RRULE:FREQ=DAILY;COUNT=3\r\n",
    );
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), source.as_bytes())
        .unwrap();
    let occurrence = contract::get_calendar_range(&f.store, &week(f.cal, "America/New_York"))
        .unwrap()
        .occurrences
        .into_iter()
        .find(|one| one.id.uid == "invite@tca" && one.id.recurrence_id.is_some())
        .expect("a Series Occurrence");
    contract::reply_event(
        &mut f.store,
        &occurrence.id,
        contract::Partstat::Tentative,
        Scope::ThisOne,
        "America/New_York",
    )
    .unwrap();
    let detail =
        json_of(contract::get_occurrence(&f.store, &occurrence.id, "America/New_York").unwrap());
    assert_eq!(detail["attendees"][0]["partstat"], "tentative");
    let changes = f.store.pending_changes().unwrap();
    assert!(
        !changes[0].target.recurrence_id.is_empty(),
        "the Reply is scoped to that Occurrence"
    );
}

#[test]
fn a_server_that_writes_schedule_status_is_judged_by_it() {
    let f = fixture();
    let answered = INVITE.replace(
        "ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:",
        "ATTENDEE;CN=Me;PARTSTAT=ACCEPTED:",
    );
    let read = |store: &Store| {
        json_of(contract::get_occurrence(store, &id(f.cal, "invite@tca", None), "UTC").unwrap())
            ["replyState"]
            .clone()
    };
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), answered.as_bytes())
        .unwrap();
    // By the stored answer's read-back alone, it reads as sent.
    assert_eq!(read(&f.store), "sent");
    let with = |status: &str| {
        answered.replace(
            "ORGANIZER;CN=Chair:",
            &format!("ORGANIZER;CN=Chair;SCHEDULE-STATUS={status}:"),
        )
    };
    // RFC 6638 §3.2.9: 1.0 is an attempt still in progress, in either branch.
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2b\""), with("1.0").as_bytes())
        .unwrap();
    assert_eq!(read(&f.store), "pending");
    // Once the Account is known to write SCHEDULE-STATUS, its absence is no
    // confirmation: the Reply is not reported as sent.
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2c\""), answered.as_bytes())
        .unwrap();
    f.store
        .set_account_schedule_status_written(f.account, true)
        .unwrap();
    assert_eq!(read(&f.store), Value::Null);
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"3\""), with("1.1").as_bytes())
        .unwrap();
    assert_eq!(read(&f.store), "sent");
    f.store
        .record_server_copy(
            f.cal,
            INVITE_HREF,
            Some("\"4\""),
            // Still to come, so the failure is worth repairing.
            with("5.1").replace(":20261216T", ":20991216T").as_bytes(),
        )
        .unwrap();
    assert_eq!(read(&f.store), "failed");
}

#[test]
fn retrying_a_primary_answer_from_an_occurrence_stays_on_the_primary() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    // A Series Invitation whose Primary already carries the answer.
    let source = INVITE
        .replace(
            "DTEND;TZID=America/New_York:20261216T100000\r\n",
            "DTEND;TZID=America/New_York:20261216T100000\r\nRRULE:FREQ=DAILY;COUNT=3\r\n",
        )
        .replace(
            "ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:",
            "ATTENDEE;CN=Me;PARTSTAT=ACCEPTED:",
        );
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), source.as_bytes())
        .unwrap();
    let occurrence = contract::get_calendar_range(&f.store, &week(f.cal, "America/New_York"))
        .unwrap()
        .occurrences
        .into_iter()
        .find(|one| one.id.uid == "invite@tca" && one.id.recurrence_id.is_some())
        .expect("a Series Occurrence");
    contract::retry_reply(&mut f.store, &occurrence.id, "UTC").unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    // The Primary's answer is retried on the Primary, not copied onto an Override.
    assert!(changes[0].target.recurrence_id.is_empty());
    assert!(changes[0].intent.to_string().contains("ACCEPTED"));
}

#[test]
fn retry_reply_resends_the_waiting_answer_and_its_scope() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let invite = id(f.cal, "invite@tca", None);
    contract::reply_event(
        &mut f.store,
        &invite,
        contract::Partstat::Tentative,
        Scope::All,
        "UTC",
    )
    .unwrap();
    let before = f.store.pending_changes().unwrap();
    contract::retry_reply(&mut f.store, &invite, "UTC").unwrap();
    let after = f.store.pending_changes().unwrap();
    // The same intent is amended in place, not duplicated.
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, before[0].id);
    assert!(after[0].intent.to_string().contains("TENTATIVE"));
    // The server copy has not stored the answer yet, so the PUT itself is
    // the change that makes the server send the REPLY: no resend needed.
    assert!(
        after[0].intent.get("resend").is_none(),
        "{}",
        after[0].intent
    );
}

#[test]
fn retrying_a_waiting_answer_the_server_already_stored_asks_for_a_resend() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let invite = id(f.cal, "invite@tca", None);
    contract::reply_event(
        &mut f.store,
        &invite,
        contract::Partstat::Accepted,
        Scope::All,
        "UTC",
    )
    .unwrap();
    // The server copy already carries the answer (a later delivery failed).
    let answered = INVITE.replace(
        "ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:",
        "ATTENDEE;CN=Me;PARTSTAT=ACCEPTED:",
    );
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), answered.as_bytes())
        .unwrap();
    contract::retry_reply(&mut f.store, &invite, "UTC").unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].intent["resend"], true, "{:?}", changes[0].intent);
}

#[test]
fn retrying_a_waiting_reply_keeps_the_uid_it_answered() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let invite = id(f.cal, "invite@tca", None);
    contract::reply_event(
        &mut f.store,
        &invite,
        contract::Partstat::Accepted,
        Scope::All,
        "UTC",
    )
    .unwrap();
    // The href is reused for another Invitation naming the same attendee:
    // retrying from that replacement must keep answering the original one,
    // so the replay's UID guard still drops the Reply instead of sending it.
    let replacement = INVITE.replace("UID:invite@tca", "UID:other@tca");
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), replacement.as_bytes())
        .unwrap();
    contract::retry_reply(&mut f.store, &id(f.cal, "other@tca", None), "UTC").unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes[0].intent["uid"], "invite@tca",
        "{:?}",
        changes[0].intent
    );
}

#[test]
fn retry_reply_without_a_waiting_change_resends_the_stored_answer() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let answered = INVITE.replace(
        "ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:",
        "ATTENDEE;CN=Me;PARTSTAT=ACCEPTED:",
    );
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), answered.as_bytes())
        .unwrap();
    let invite = id(f.cal, "invite@tca", None);
    contract::retry_reply(&mut f.store, &invite, "UTC").unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert!(changes[0].intent.to_string().contains("ACCEPTED"));
    assert!(changes[0].target.recurrence_id.is_empty());
    // The answer is already stored: the retry must ask for a resend, or the
    // PUT would write the same PARTSTAT and settle with no new REPLY.
    assert_eq!(changes[0].intent["resend"], true);
}

/// A Reply can only be sent again while the server would still deliver it,
/// whether it still waits to be sent or the server already has it.
#[test]
fn a_reply_the_server_would_not_deliver_is_not_retried() {
    const CLIENT: &str =
        "this Invitation asks the calendar client to send its Reply, which tca doesn't do";
    const TURNED_OFF: &str =
        "this Invitation's organizer turned scheduling off, so a Reply wouldn't be delivered";
    let client = |raw: &str| raw.replace("ATTENDEE;CN=Me", "ATTENDEE;SCHEDULE-AGENT=CLIENT;CN=Me");
    let organizer = |raw: &str| raw.replace("ORGANIZER;", "ORGANIZER;SCHEDULE-AGENT=NONE;");
    for waiting in [true, false] {
        let mut f = fixture();
        f.store.set_account_scheduling(f.account, true).unwrap();
        let invite = id(f.cal, "invite@tca", None);
        if waiting {
            contract::reply_event(
                &mut f.store,
                &invite,
                contract::Partstat::Declined,
                Scope::All,
                "UTC",
            )
            .unwrap();
        }
        let answered = INVITE.replace("PARTSTAT=NEEDS-ACTION", "PARTSTAT=DECLINED");
        let queued = f.store.pending_changes().unwrap();
        for (raw, expected) in [
            (client(&answered), CLIENT),
            (organizer(&answered), TURNED_OFF),
        ] {
            f.store
                .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), raw.as_bytes())
                .unwrap();
            let err = contract::retry_reply(&mut f.store, &invite, "UTC").unwrap_err();
            assert_eq!(err.kind, ErrorKind::ReadOnly);
            assert_eq!(err.message, expected, "waiting: {waiting}");
        }
        f.store
            .record_server_copy(f.cal, INVITE_HREF, Some("\"3\""), answered.as_bytes())
            .unwrap();
        f.store.set_account_scheduling(f.account, false).unwrap();
        let err = contract::retry_reply(&mut f.store, &invite, "UTC").unwrap_err();
        assert_eq!(err.kind, ErrorKind::ReadOnly);
        assert!(err.message.contains("no CalDAV scheduling"), "{err:?}");
        assert_eq!(f.store.pending_changes().unwrap(), queued);
    }
}

#[test]
fn an_unanswered_invitation_has_no_reply_to_retry() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let invite = id(f.cal, "invite@tca", None);
    let err = contract::retry_reply(&mut f.store, &invite, "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(err.message, "there is no Reply to retry");
    assert!(f.store.pending_changes().unwrap().is_empty());
}

#[test]
fn get_occurrence_finds_a_series_occurrence_outside_any_visible_range() {
    let f = fixture();
    let detail = json_of(
        contract::get_occurrence(
            &f.store,
            &id(f.cal, "weekly@tca", Some("20261229T100000Z")),
            "UTC",
        )
        .unwrap(),
    );
    assert_eq!(
        detail["occurrence"]["start"]["local"],
        "2026-12-29T10:00:00"
    );
    assert_eq!(detail["occurrence"]["isSeries"], true);

    let err = contract::get_occurrence(
        &f.store,
        &id(f.cal, "weekly@tca", Some("20270112T100000Z")),
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound, "COUNT=4 ends on Jan 5");
}

#[test]
fn update_event_queues_a_pending_change_and_returns_the_changed_occurrence() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    let result = json_of(
        contract::update_event(
            &mut f.store,
            &standup,
            &fields(Some(" Daily "), None, None),
            Scope::All,
            "Europe/Berlin",
        )
        .unwrap(),
    );
    assert_eq!(result["removed"], json!([]));
    assert_eq!(result["upserted"][0]["title"], "Daily");
    assert_eq!(result["upserted"][0]["pending"], true);

    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    assert_eq!(titles(&range)[0], "Daily");
}

#[test]
fn mutations_validate_before_queueing_anything() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    let err = contract::update_event(
        &mut f.store,
        &standup,
        &fields(Some("  "), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    let invite = id(f.cal, "invite@tca", None);
    let err = contract::update_event(
        &mut f.store,
        &invite,
        &fields(Some("Mine"), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);

    // This one and this-and-following are refused for a one-off, not
    // widened to the whole Event.
    for scope in [Scope::ThisOne, Scope::ThisAndFollowing] {
        let err = contract::update_event(
            &mut f.store,
            &standup,
            &fields(Some("X"), None, None),
            scope,
            "UTC",
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
        let err = contract::delete_event(&mut f.store, &standup, scope, "UTC").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
    }

    let gone = id(f.cal, "gone@tca", None);
    let err = contract::delete_event(&mut f.store, &gone, Scope::All, "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);

    // An Occurrence the Series no longer has (COUNT=4 ends on Jan 5) must
    // not reach the whole Series.
    let stale = id(f.cal, "weekly@tca", Some("20270112T100000Z"));
    let err = contract::delete_event(&mut f.store, &stale, Scope::All, "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    let err = contract::update_event(
        &mut f.store,
        &stale,
        &fields(Some("X"), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);

    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

#[test]
fn delete_event_removes_every_occurrence_of_the_event() {
    let mut f = fixture();
    let weekly = id(f.cal, "weekly@tca", Some("20261222T100000Z"));
    let result = json_of(contract::delete_event(&mut f.store, &weekly, Scope::All, "UTC").unwrap());
    assert_eq!(result["upserted"], json!([]));
    assert_eq!(
        result["removed"],
        json!([{"calendarId": f.cal.raw(), "uid": "weekly@tca", "recurrenceId": null}])
    );
    let mut query = week(f.cal, "UTC");
    query.to_date = "2026-12-31".into();
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    assert!(
        !titles(&range)
            .iter()
            .any(|title| title.starts_with("Weekly"))
    );
}

/// A weekly Invitation from someone else to `me@example.org`.
const INVITE_SERIES: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:invite-series@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\n\
DTEND:20261215T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=3\r\n\
SUMMARY:Board\r\n\
ORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

#[test]
fn an_incoming_invitation_is_deleted_whole_but_never_edited() {
    let mut f = fixture();
    // What discovery stores from the principal's address set.
    f.store
        .set_account_user_addresses(f.account, &["me@example.org".into()])
        .unwrap();
    let invite = id(f.cal, "invite@tca", None);
    let err = contract::update_event(
        &mut f.store,
        &invite,
        &fields(Some("Mine"), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);

    let result = json_of(contract::delete_event(&mut f.store, &invite, Scope::All, "UTC").unwrap());
    assert_eq!(
        result["removed"],
        json!([{"calendarId": f.cal.raw(), "uid": "invite@tca", "recurrenceId": null}])
    );
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "delete");
    assert_eq!(changes[0].intent["theirs"], true);
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    assert!(!titles(&range).contains(&"Planning"));
}

#[test]
fn an_invitation_series_is_deleted_whole_never_by_occurrence() {
    let mut f = fixture();
    f.store
        .set_account_user_addresses(f.account, &["me@example.org".into()])
        .unwrap();
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/invite-series.ics",
            Some("\"1\""),
            INVITE_SERIES.as_bytes(),
        )
        .unwrap();
    let occurrence = id(f.cal, "invite-series@tca", Some("20261222T100000Z"));
    for scope in [Scope::ThisOne, Scope::ThisAndFollowing] {
        let err = contract::delete_event(&mut f.store, &occurrence, scope, "UTC").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{scope:?}");
    }
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);

    contract::delete_event(&mut f.store, &occurrence, Scope::All, "UTC").unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].intent["theirs"], true);
}

/// An Event `organizer` runs, with `attendee` invited.
fn add_meeting(f: &mut Fixture, organizer: &str, attendee: &str) -> OccurrenceId {
    f.store.set_account_scheduling(f.account, true).unwrap();
    let raw = STANDUP.replace("standup@tca", "hosted@tca").replace(
        "SUMMARY:Standup",
        &format!(
            "SUMMARY:Hosted\r\nORGANIZER:mailto:{organizer}\r\n\
             ATTENDEE;PARTSTAT=ACCEPTED:mailto:{attendee}"
        ),
    );
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/hosted.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    id(f.cal, "hosted@tca", None)
}

fn retitle(f: &mut Fixture, id: &OccurrenceId) -> Result<contract::MutationResult, ApiError> {
    contract::update_event(
        &mut f.store,
        id,
        &fields(Some("Renamed"), None, None),
        Scope::All,
        "UTC",
    )
}

#[test]
fn an_event_i_organize_with_attendees_is_mine_to_change_under_any_alias() {
    for organizer in ["me@example.org", "Alias@Example.org"] {
        let mut f = fixture();
        // What discovery stores from the principal's address set.
        f.store
            .set_account_user_addresses(
                f.account,
                &[
                    "mailto:me@example.org".into(),
                    "mailto:alias@example.org".into(),
                ],
            )
            .unwrap();
        let hosted = add_meeting(&mut f, organizer, "other@example.org");
        let edited = json_of(retitle(&mut f, &hosted).unwrap());
        assert_eq!(edited["upserted"][0]["title"], "Renamed");
        assert_eq!(edited["upserted"][0]["readOnly"], false);
        assert_eq!(edited["upserted"][0]["isInvitation"], false);

        contract::delete_event(&mut f.store, &hosted, Scope::All, "UTC").unwrap();
        let changes = f.store.pending_changes().unwrap();
        assert_eq!(changes.last().unwrap().kind, "delete");
        assert_eq!(changes.last().unwrap().intent["theirs"], false);
    }
}

#[test]
fn a_shared_event_someone_else_organizes_without_me_stays_read_only() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "chair@example.org", "other@example.org");
    assert_eq!(
        retitle(&mut f, &hosted).unwrap_err().kind,
        ErrorKind::ReadOnly
    );
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

#[test]
fn without_a_known_address_no_meeting_is_mine() {
    let mut f = fixture_for_address("");
    let hosted = add_meeting(&mut f, "me@example.org", "other@example.org");
    assert_eq!(
        retitle(&mut f, &hosted).unwrap_err().kind,
        ErrorKind::ReadOnly
    );
    let err = contract::delete_event(&mut f.store, &hosted, Scope::All, "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
    assert!(err.message.contains("email address"), "{}", err.message);
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

/// Whether the week range shows the Event titled `title` as an Invitation.
fn shown_as_invitation(f: &Fixture, title: &str) -> bool {
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["title"] == title)
        .unwrap()["isInvitation"]
        .as_bool()
        .unwrap()
}

fn accept(f: &mut Fixture, id: &OccurrenceId) -> Result<contract::MutationResult, ApiError> {
    contract::reply_event(
        &mut f.store,
        id,
        contract::Partstat::Accepted,
        Scope::All,
        "UTC",
    )
}

#[test]
fn a_manual_alias_makes_a_stored_invitation_mine_to_answer() {
    let mut f = fixture();
    let invite = add_meeting(&mut f, "chair@example.org", "alias@example.org");
    assert!(!shown_as_invitation(&f, "Hosted"));
    assert_eq!(
        accept(&mut f, &invite).unwrap_err().kind,
        ErrorKind::Validation
    );
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);

    set_alias_addresses(&f.store, f.account, &["Alias@Example.org".into()]).unwrap();
    assert!(shown_as_invitation(&f, "Hosted"));
    accept(&mut f, &invite).unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "reply");
}

fn aliases(f: &Fixture) -> Vec<String> {
    let accounts = f.store.accounts().unwrap();
    let account = accounts.into_iter().find(|one| one.id == f.account);
    account.unwrap().alias_addresses
}

#[test]
fn a_manual_alias_makes_a_meeting_it_organizes_mine_to_change() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "alias@example.org", "other@example.org");
    assert_eq!(
        retitle(&mut f, &hosted).unwrap_err().kind,
        ErrorKind::ReadOnly
    );

    set_alias_addresses(&f.store, f.account, &["alias@example.org".into()]).unwrap();
    let edited = json_of(retitle(&mut f, &hosted).unwrap());
    assert_eq!(edited["upserted"][0]["title"], "Renamed");
    contract::delete_event(&mut f.store, &hosted, Scope::All, "UTC").unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.last().unwrap().intent["theirs"], false);
}

#[test]
fn manual_aliases_count_besides_the_server_addresses_or_the_email_address() {
    // Without a server address set the email address counts; with one, only
    // the addresses in it do.
    for (server, mine) in [
        (vec![], "me@example.org"),
        (
            vec!["mailto:Server@Example.org".to_owned()],
            "server@example.org",
        ),
    ] {
        let mut f = fixture();
        f.store
            .set_account_user_addresses(f.account, &server)
            .unwrap();
        // The second repeats what the Account already has.
        let both = ["alias@example.org".to_owned(), mine.to_owned()];
        set_alias_addresses(&f.store, f.account, &both).unwrap();
        for attendee in [mine, "alias@example.org"] {
            add_meeting(&mut f, "chair@example.org", attendee);
            assert!(shown_as_invitation(&f, "Hosted"), "{attendee}");
        }

        // Without the aliases, what the Account has itself still counts.
        set_alias_addresses(&f.store, f.account, &[]).unwrap();
        assert!(!shown_as_invitation(&f, "Hosted"));
        add_meeting(&mut f, "chair@example.org", mine);
        assert!(shown_as_invitation(&f, "Hosted"));
    }
}

#[test]
fn manual_aliases_are_tidied_and_an_empty_list_clears_them() {
    let f = fixture();
    let typed = [
        "  Alias@Example.org ",
        "MAILTO:second@example.org",
        "",
        "mailto:alias@example.org",
        "second@example.org",
        " mailto: ",
    ];
    set_alias_addresses(&f.store, f.account, &typed.map(String::from)).unwrap();
    assert_eq!(aliases(&f), ["Alias@Example.org", "second@example.org"]);

    set_alias_addresses(&f.store, f.account, &[" ".into()]).unwrap();
    assert_eq!(aliases(&f), Vec::<String>::new());
}

#[test]
fn an_invalid_alias_is_named_and_changes_nothing() {
    let f = fixture();
    set_alias_addresses(&f.store, f.account, &["kept@example.org".into()]).unwrap();
    for bad in [
        "alias",
        "@example.org",
        "alias@",
        "a@b@example.org",
        "a b@example.org",
        "a\u{7}@example.org",
        "a/b@example.org",
        "<alias@example.org>",
        "\"a\"@example.org",
        "a,b@example.org",
        "a;b@example.org",
    ] {
        let list = ["new@example.org".to_owned(), bad.to_owned()];
        let err = ApiError::from(set_alias_addresses(&f.store, f.account, &list).unwrap_err());
        assert_eq!(err.kind, ErrorKind::Validation, "{bad}");
        assert_eq!(err.message, format!("{bad:?} is not an email address"));
        assert_eq!(aliases(&f), ["kept@example.org"], "{bad}");
    }
}

#[test]
fn aliases_for_an_account_that_is_gone_are_not_found() {
    let f = fixture();
    let gone = tca_core::store::AccountId::from_raw(f.account.raw() + 1);
    let err = set_alias_addresses(&f.store, gone, &["alias@example.org".into()]).unwrap_err();
    assert_eq!(ApiError::from(err).kind, ErrorKind::NotFound);
    assert_eq!(aliases(&f), Vec::<String>::new());
}

#[test]
fn manual_aliases_outlast_a_new_server_address_set_and_a_reopen() {
    let mut f = fixture();
    set_alias_addresses(&f.store, f.account, &["alias@example.org".into()]).unwrap();
    // What discovery, a sync and a new login do.
    f.store
        .set_account_user_addresses(f.account, &["mailto:server@example.org".into()])
        .unwrap();
    f.store = Store::open(&f._dir.path().join("tca.db")).unwrap();
    assert_eq!(aliases(&f), ["alias@example.org"]);
    add_meeting(&mut f, "chair@example.org", "alias@example.org");
    assert!(shown_as_invitation(&f, "Hosted"));
}

#[test]
fn a_manual_alias_counts_for_its_own_account_only() {
    let mut f = fixture();
    let other = f
        .store
        .add_account(&NewAccount {
            base_url: "https://dav.example.com/".into(),
            username: "other".into(),
            email_address: "other@example.com".into(),
        })
        .unwrap();
    set_alias_addresses(&f.store, other, &["alias@example.org".into()]).unwrap();
    add_meeting(&mut f, "chair@example.org", "alias@example.org");
    assert!(!shown_as_invitation(&f, "Hosted"));
    assert_eq!(aliases(&f), Vec::<String>::new());
}

/// Puts the Calendar in a state that refuses every write.
fn close_calendar(f: &mut Fixture, state: &str) {
    match state {
        "read-only" => {
            f.store.set_calendar_read_only(f.cal, true).unwrap();
        }
        "disabled" => {
            f.store.set_calendar_disabled(f.cal, true).unwrap();
        }
        _ => f.store.mark_calendar_gone(f.cal).unwrap(),
    };
}

#[test]
fn an_event_i_organize_still_respects_its_calendar_state() {
    for state in ["read-only", "disabled", "gone"] {
        let mut f = fixture();
        let hosted = add_meeting(&mut f, "me@example.org", "other@example.org");
        close_calendar(&mut f, state);
        assert_eq!(
            retitle(&mut f, &hosted).unwrap_err().kind,
            ErrorKind::ReadOnly,
            "{state}"
        );
        assert_eq!(f.store.pending_changes().unwrap(), vec![]);
    }
}

#[test]
fn a_meeting_that_names_me_nowhere_is_deleted_whole_but_never_edited() {
    // Such as the user's own, written under an address the server no longer
    // lists: it would otherwise stay in their Calendar for good.
    let mut f = fixture();
    let raw = STANDUP.replace("standup@tca", "theirs@tca").replace(
        "SUMMARY:Standup",
        "SUMMARY:Theirs\r\nORGANIZER:mailto:Someone\r\n\
         ATTENDEE;PARTSTAT=ACCEPTED:mailto:other@example.org\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3",
    );
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/theirs.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    let whole = id(f.cal, "theirs@tca", None);
    assert_eq!(
        retitle(&mut f, &whole).unwrap_err().kind,
        ErrorKind::ReadOnly
    );
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let one = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["title"] == "Theirs")
        .unwrap();
    let one = id(
        f.cal,
        "theirs@tca",
        Some(one["id"]["recurrenceId"].as_str().unwrap()),
    );
    for scope in [Scope::ThisOne, Scope::ThisAndFollowing] {
        let err = contract::delete_event(&mut f.store, &one, scope, "UTC").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
    }
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);

    contract::delete_event(&mut f.store, &one, Scope::All, "UTC").unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "delete");
    assert_eq!(changes[0].intent["theirs"], true);
}

#[test]
fn an_invitation_naming_me_only_on_an_override_can_be_deleted() {
    let mut f = fixture();
    let raw = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:override-invite@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\n\
DTEND:20261215T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=2\r\n\
SUMMARY:Board\r\n\
ORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:other@example.org\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:override-invite@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\n\
DTSTART:20261222T103000Z\r\n\
DTEND:20261222T113000Z\r\n\
SUMMARY:Board (moved)\r\n\
ORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/override-invite.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    let occurrence = id(f.cal, "override-invite@tca", Some("20261222T100000Z"));
    let result =
        json_of(contract::delete_event(&mut f.store, &occurrence, Scope::All, "UTC").unwrap());
    assert_eq!(
        result["removed"],
        json!([{"calendarId": f.cal.raw(), "uid": "override-invite@tca", "recurrenceId": null}])
    );
}

#[test]
fn deleting_an_invitation_respects_its_calendar_state() {
    for state in ["read-only", "disabled", "gone"] {
        let mut f = fixture();
        // A known address, so the refusal is the Calendar's, not identity's.
        f.store
            .set_account_user_addresses(f.account, &["me@example.org".into()])
            .unwrap();
        close_calendar(&mut f, state);
        let err = contract::delete_event(
            &mut f.store,
            &id(f.cal, "invite@tca", None),
            Scope::All,
            "UTC",
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::ReadOnly, "{state}");
        assert_eq!(f.store.pending_changes().unwrap(), vec![], "{state}");
    }
}

#[test]
fn a_conflict_can_only_be_discarded_or_retried() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    contract::update_event(
        &mut f.store,
        &standup,
        &fields(Some("Daily"), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let change = contract::list_pending_changes(&f.store).unwrap()[0].change_id;
    let stored = f.store.pending_changes().unwrap()[0].id;
    f.store.mark_conflict(stored, "event-gone").unwrap();

    let listed = json_of(contract::list_pending_changes(&f.store).unwrap());
    assert_eq!(
        listed,
        json!([{
            "changeId": change,
            "occurrenceId": {"calendarId": f.cal.raw(), "uid": "standup@tca", "recurrenceId": null},
            "kind": "edit",
            "state": "conflict",
            "conflictReason": "event-gone",
            // A Conflict still shows the user's version in the local view.
            "title": "Daily",
            "attempts": 0,
        }])
    );

    assert_eq!(
        contract::retry_pending_change(&f.store, change).unwrap(),
        f.cal.raw()
    );
    let listed = json_of(contract::list_pending_changes(&f.store).unwrap());
    assert_eq!(listed[0]["state"], "pending");
    assert_eq!(listed[0]["title"], "Daily");

    assert_eq!(
        contract::discard_pending_change(&mut f.store, change).unwrap(),
        f.cal.raw()
    );
    assert_eq!(
        json_of(contract::list_pending_changes(&f.store).unwrap()),
        json!([])
    );
    let err = contract::discard_pending_change(&mut f.store, change).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
}

#[test]
fn sync_status_counts_changes_per_account() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    contract::update_event(
        &mut f.store,
        &standup,
        &fields(Some("Daily"), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let status = json_of(contract::get_sync_status(&f.store).unwrap());
    assert_eq!(status["pending"], 1);
    assert_eq!(status["conflicts"], 0);
    assert_eq!(status["accounts"][0]["emailAddress"], "me@example.org");
    assert_eq!(status["accounts"][0]["needsLogin"], false);
    assert_eq!(status["accounts"][0]["pending"], 1);
}

#[test]
fn list_calendars_names_every_calendar_with_its_account() {
    let f = fixture();
    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["id"], f.cal.raw());
    assert_eq!(calendars[0]["name"], "Work");
    assert!(calendars[0]["accountId"].is_i64());
    assert_eq!(calendars[0]["gone"], false);
    // Hrefs stay inside the core.
    assert_eq!(calendars[0].get("href"), None);
}

#[test]
fn gone_calendar_contract_is_read_only_and_only_its_removal_is_allowed() {
    let mut f = fixture();
    f.store.mark_calendar_gone(f.cal).unwrap();

    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["gone"], true);

    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    assert!(
        range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .all(|occurrence| occurrence["readOnly"] == true)
    );

    assert!(
        contract::update_event(
            &mut f.store,
            &id(f.cal, "standup@tca", None),
            &EventFields {
                calendar_id: None,
                title: Some("Changed".into()),
                ..EventFields::default()
            },
            Scope::All,
            "Europe/Berlin",
        )
        .is_err()
    );

    assert!(contract::remove_calendar(&mut f.store, f.cal.raw()).is_ok());
    assert!(contract::list_calendars(&f.store).unwrap().is_empty());
}

#[test]
fn create_event_refuses_a_gone_calendar() {
    let mut f = fixture();
    f.store.mark_calendar_gone(f.cal).unwrap();
    let err = contract::create_event(
        &mut f.store,
        &NewEvent {
            categories: None,
            class: None,
            transparency: None,
            calendar_id: f.cal.raw(),
            title: "Not sent".into(),
            location: None,
            description: None,
            all_day: false,
            start: "2026-12-14T09:00".into(),
            end: "2026-12-14T10:00".into(),
            reminders: None,
            recurrence: None,
            attendees: vec![],
        },
        "Europe/Berlin",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
}

#[test]
fn set_calendar_color_accepts_presets_and_any_opaque_hex() {
    let f = fixture();
    // The presets stay valid, whatever their case.
    for preset in [
        "#6e56cf", "#0B8FD6", "#12A37F", "#d98a0b", "#d9473f", "#d63f8c", "#5a7d8f",
    ] {
        contract::set_calendar_color(&f.store, f.cal.raw(), preset).unwrap();
    }

    // A custom colour is accepted and stored lowercase.
    contract::set_calendar_color(&f.store, f.cal.raw(), "#A1B2C3").unwrap();
    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["color"], "#a1b2c3");

    // Anything but one opaque #rrggbb hex value is refused.
    for bad in INVALID_COLORS {
        let err = contract::set_calendar_color(&f.store, f.cal.raw(), bad).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{bad:?} was accepted");
    }

    let err = contract::set_calendar_color(&f.store, 9999, "#d63f8c").unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
}

#[test]
fn set_calendar_color_refuses_a_gone_calendar() {
    let mut f = fixture();
    f.store.mark_calendar_gone(f.cal).unwrap();
    let err = contract::set_calendar_color(&f.store, f.cal.raw(), "#d63f8c").unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
}

#[test]
fn set_calendar_hidden_hides_and_shows_a_calendar_in_the_list() {
    let mut f = fixture();
    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["hidden"], false);

    contract::set_calendar_hidden(&f.store, f.cal.raw(), true).unwrap();
    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["hidden"], true);
    contract::set_calendar_hidden(&f.store, f.cal.raw(), false).unwrap();
    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["hidden"], false);

    // A read-only Calendar hides like any other; a gone one has no toggle.
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_hidden(&f.store, f.cal.raw(), true).unwrap();
    f.store.mark_calendar_gone(f.cal).unwrap();
    let err = contract::set_calendar_hidden(&f.store, f.cal.raw(), false).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
    let err = contract::set_calendar_hidden(&f.store, 9999, true).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
}

#[test]
fn disabling_a_calendar_is_independent_of_hidden_and_refuses_gone() {
    let mut f = fixture();
    contract::set_calendar_hidden(&f.store, f.cal.raw(), true).unwrap();
    contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap();
    let view = &contract::list_calendars(&f.store).unwrap()[0];
    assert!(view.disabled);
    assert!(view.hidden, "disabling leaves visibility untouched");
    contract::set_calendar_disabled(&f.store, f.cal.raw(), false).unwrap();
    let view = &contract::list_calendars(&f.store).unwrap()[0];
    assert!(!view.disabled);
    assert!(view.hidden, "re-enabling restores prior visibility");

    f.store.mark_calendar_gone(f.cal).unwrap();
    let err = contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap_err();
    assert!(err.message.contains("gone from the server"), "{err:?}");
    let err = contract::set_calendar_disabled(&f.store, 9999, true).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
}

#[test]
fn a_display_name_overrides_the_server_name_everywhere_it_is_named() {
    let f = fixture();
    contract::set_calendar_display_name(&f.store, f.cal.raw(), "  My Work  ").unwrap();
    let view = &contract::list_calendars(&f.store).unwrap()[0];
    assert_eq!(view.name, "My Work");
    assert_eq!(view.server_name, "Work");
    assert_eq!(view.display_name_override.as_deref(), Some("My Work"));

    // A server-side rename neither clobbers the override nor the effective name.
    f.store
        .refresh_calendar(
            f.account,
            "/dav/calendars/me/work/",
            "Renamed on server",
            false,
        )
        .unwrap();
    let view = &contract::list_calendars(&f.store).unwrap()[0];
    assert_eq!(view.name, "My Work");
    assert_eq!(view.server_name, "Renamed on server");

    // Clearing (empty or blank) restores the server name.
    contract::set_calendar_display_name(&f.store, f.cal.raw(), "   ").unwrap();
    let view = &contract::list_calendars(&f.store).unwrap()[0];
    assert_eq!(view.name, "Renamed on server");
    assert_eq!(view.display_name_override, None);
    assert_eq!(view.server_name, "Renamed on server");
}

#[test]
fn a_display_name_is_allowed_on_disabled_and_read_only_but_not_gone() {
    let mut f = fixture();
    contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap();
    contract::set_calendar_display_name(&f.store, f.cal.raw(), "Dormant").unwrap();
    assert_eq!(
        contract::list_calendars(&f.store).unwrap()[0].name,
        "Dormant"
    );

    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_display_name(&f.store, f.cal.raw(), "Still dormant").unwrap();

    f.store.mark_calendar_gone(f.cal).unwrap();
    let err = contract::set_calendar_display_name(&f.store, f.cal.raw(), "Frozen").unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
}

#[test]
fn a_default_reminder_is_a_local_preference_allowed_on_read_only_hidden_and_disabled_but_not_gone()
{
    let mut f = fixture();
    contract::set_calendar_default_reminder(&f.store, f.cal.raw(), Some(15)).unwrap();
    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["defaultReminder"], 15);

    // Read-only, Hidden and Disabled Calendars keep their local preference.
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_default_reminder(&f.store, f.cal.raw(), Some(-30)).unwrap();
    contract::set_calendar_hidden(&f.store, f.cal.raw(), true).unwrap();
    contract::set_calendar_default_reminder(&f.store, f.cal.raw(), Some(5)).unwrap();
    contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap();
    contract::set_calendar_default_reminder(&f.store, f.cal.raw(), Some(0)).unwrap();
    assert_eq!(
        contract::list_calendars(&f.store).unwrap()[0].default_reminder,
        Some(0)
    );

    // A year either side is the span; anything beyond is refused.
    let span = 366 * 24 * 60;
    contract::set_calendar_default_reminder(&f.store, f.cal.raw(), Some(span)).unwrap();
    contract::set_calendar_default_reminder(&f.store, f.cal.raw(), Some(-span)).unwrap();
    let err =
        contract::set_calendar_default_reminder(&f.store, f.cal.raw(), Some(span + 1)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    let err = contract::set_calendar_default_reminder(&f.store, f.cal.raw(), Some(-span - 1))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    // Clearing is always in range.
    contract::set_calendar_default_reminder(&f.store, f.cal.raw(), None).unwrap();
    assert_eq!(
        contract::list_calendars(&f.store).unwrap()[0].default_reminder,
        None
    );

    f.store.mark_calendar_gone(f.cal).unwrap();
    let err = contract::set_calendar_default_reminder(&f.store, f.cal.raw(), Some(5)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
    let err = contract::set_calendar_default_reminder(&f.store, 9999, Some(5)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
}

#[test]
fn setting_a_default_calendar_reports_it_on_exactly_one_and_replaces_it() {
    let f = fixture();
    let other_account = f
        .store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "you@example.org".into(),
            email_address: "Home".into(),
        })
        .unwrap();
    let home = f
        .store
        .add_calendar(other_account, "/dav/calendars/you/home/", "Home")
        .unwrap();
    let defaults = |store: &Store| {
        contract::list_calendars(store)
            .unwrap()
            .into_iter()
            .filter(|calendar| calendar.is_default)
            .map(|calendar| calendar.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(defaults(&f.store), Vec::<i64>::new());

    contract::set_calendar_default(&f.store, f.cal.raw()).unwrap();
    assert_eq!(defaults(&f.store), vec![f.cal.raw()]);

    // One default for the whole app: another Account's Calendar replaces it.
    contract::set_calendar_default(&f.store, home.raw()).unwrap();
    assert_eq!(defaults(&f.store), vec![home.raw()]);

    // A Calendar added later is not default.
    let later = f
        .store
        .add_calendar(other_account, "/dav/calendars/you/later/", "Later")
        .unwrap();
    assert_eq!(defaults(&f.store), vec![home.raw()]);
    assert_ne!(later.raw(), home.raw());
}

#[test]
fn a_gone_calendar_cannot_become_the_default() {
    let mut f = fixture();
    f.store.mark_calendar_gone(f.cal).unwrap();
    let err = contract::set_calendar_default(&f.store, f.cal.raw()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
    let err = contract::set_calendar_default(&f.store, 9999).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert!(
        contract::list_calendars(&f.store)
            .unwrap()
            .iter()
            .all(|c| !c.is_default)
    );
}

#[test]
fn removing_the_default_calendar_clears_it() {
    let mut f = fixture();
    contract::set_calendar_default(&f.store, f.cal.raw()).unwrap();
    // A gone Calendar keeps its row (and the default) until it is removed.
    f.store.mark_calendar_gone(f.cal).unwrap();
    assert!(contract::list_calendars(&f.store).unwrap()[0].is_default);

    contract::remove_calendar(&mut f.store, f.cal.raw()).unwrap();
    let later = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/later/", "Later")
        .unwrap();
    let calendars = contract::list_calendars(&f.store).unwrap();
    assert_eq!(calendars.len(), 1);
    assert_eq!(calendars[0].id, later.raw());
    assert!(!calendars[0].is_default);
}

#[test]
fn reminder_sound_is_a_local_preference_on_by_default() {
    let f = fixture();
    assert!(contract::get_reminder_sound(&f.store).unwrap());
    contract::set_reminder_sound(&f.store, false).unwrap();
    assert!(!contract::get_reminder_sound(&f.store).unwrap());
    // Setting the same value twice is harmless.
    contract::set_reminder_sound(&f.store, false).unwrap();
    assert!(!contract::get_reminder_sound(&f.store).unwrap());
    contract::set_reminder_sound(&f.store, true).unwrap();
    assert!(contract::get_reminder_sound(&f.store).unwrap());
}

#[test]
fn the_language_is_a_local_preference_following_the_system_by_default() {
    use contract::LanguagePreference;
    let f = fixture();
    assert_eq!(
        contract::get_language(&f.store).unwrap(),
        LanguagePreference::System
    );
    for chosen in [
        LanguagePreference::De,
        LanguagePreference::En,
        LanguagePreference::System,
    ] {
        contract::set_language(&f.store, chosen).unwrap();
        assert_eq!(contract::get_language(&f.store).unwrap(), chosen);
    }
    assert!(contract::list_pending_changes(&f.store).unwrap().is_empty());
}

#[test]
fn an_unknown_stored_language_follows_the_system() {
    let f = fixture();
    f.store.set_language("fr").unwrap();
    assert_eq!(
        contract::get_language(&f.store).unwrap(),
        contract::LanguagePreference::System
    );
}

#[test]
fn a_disabled_calendar_refuses_edits_and_reports_its_events_read_only() {
    let mut f = fixture();
    let occ = id(f.cal, "standup@tca", None);
    contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap();

    let err = contract::create_event(
        &mut f.store,
        &NewEvent {
            categories: None,
            class: None,
            transparency: None,
            calendar_id: f.cal.raw(),
            title: "Not sent".into(),
            location: None,
            description: None,
            all_day: false,
            start: "2026-12-14T09:00".into(),
            end: "2026-12-14T10:00".into(),
            reminders: None,
            recurrence: None,
            attendees: vec![],
        },
        "Europe/Berlin",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
    assert!(err.message.contains("disabled"), "{err:?}");

    let detail = json_of(contract::get_occurrence(&f.store, &occ, "Europe/Berlin").unwrap());
    assert_eq!(detail["occurrence"]["readOnly"], json!(true));
    assert_eq!(
        detail["occurrence"]["calendarDisabled"],
        json!(true),
        "the cause is Disabled, not Read-only"
    );
}

#[test]
fn held_changes_on_a_disabled_calendar_leave_status_but_not_the_removal_count() {
    let mut f = fixture();
    contract::create_event(
        &mut f.store,
        &NewEvent {
            categories: None,
            class: None,
            transparency: None,
            calendar_id: f.cal.raw(),
            title: "Held".into(),
            location: None,
            description: None,
            all_day: false,
            start: "2026-12-14T09:00".into(),
            end: "2026-12-14T10:00".into(),
            reminders: None,
            recurrence: None,
            attendees: vec![],
        },
        "Europe/Berlin",
    )
    .unwrap();
    assert_eq!(contract::get_sync_status(&f.store).unwrap().pending, 1);

    contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap();
    let status = contract::get_sync_status(&f.store).unwrap();
    assert_eq!(status.pending, 0, "held intents leave status reporting");
    assert_eq!(status.accounts[0].pending, 0);
    assert_eq!(
        f.store.accounts().unwrap()[0].unsynced_changes,
        1,
        "but still count in the Account-removal warning"
    );

    contract::set_calendar_disabled(&f.store, f.cal.raw(), false).unwrap();
    assert_eq!(contract::get_sync_status(&f.store).unwrap().pending, 1);
}

#[test]
fn remove_calendar_refuses_a_live_calendar() {
    let mut f = fixture();
    let err = contract::remove_calendar(&mut f.store, f.cal.raw()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn occurrence_ids_round_trip_through_json() {
    let wire = json!({"calendarId": 3, "uid": "u@tca", "recurrenceId": "20261215T100000Z"});
    let id: OccurrenceId = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(json_of(&id), wire);
    let scope: Scope = serde_json::from_value(json!("thisAndFollowing")).unwrap();
    assert_eq!(scope, Scope::ThisAndFollowing);
}

const SOGO_SERIES_HREF: &str = "/dav/calendars/me/work/sogo-weekly.ics";

fn with_sogo_series(f: &Fixture) {
    let raw = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/ical-corpus/sogo-weekly-timed-series.ics"),
    )
    .unwrap();
    let raw = String::from_utf8(raw)
        .unwrap()
        // Both VEVENTs (not their VALARMs) become an Invitation to me.
        .replace(
            "SUMMARY:Weekly\r\nCLASS",
            "SUMMARY:Weekly\r\nORGANIZER:mailto:chair@example.org\r\n\
             ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\nCLASS",
        );
    f.store
        .record_server_copy(f.cal, SOGO_SERIES_HREF, Some("\"1\""), raw.as_bytes())
        .unwrap();
}

#[test]
fn a_reply_to_one_occurrence_leaves_the_others_unanswered() {
    let f = fixture();
    with_sogo_series(&f);
    // SOGo writes the Override's RECURRENCE-ID in UTC; the Reply targets
    // it as written.
    let target = Target {
        calendar: f.cal,
        href: SOGO_SERIES_HREF.into(),
        recurrence_id: "20261221T080000Z".into(),
    };
    pending::queue_reply(
        &f.store,
        &target,
        "1885F7-6B1EBD00-5-27665E80",
        "mailto:me@example.org",
        "ACCEPTED",
    )
    .unwrap();
    let uid = "1885F7-6B1EBD00-5-27665E80";
    let answered = json_of(
        contract::get_occurrence(&f.store, &id(f.cal, uid, Some("20261221T090000")), "UTC")
            .unwrap(),
    );
    assert_eq!(answered["replyState"], "pending");
    let other = json_of(
        contract::get_occurrence(&f.store, &id(f.cal, uid, Some("20261214T090000")), "UTC")
            .unwrap(),
    );
    assert_eq!(other["replyState"], Value::Null);

    // The pending list addresses the Occurrence the way get_calendar_range does.
    let listed = json_of(contract::list_pending_changes(&f.store).unwrap());
    assert_eq!(listed[0]["occurrenceId"]["recurrenceId"], "20261221T090000");
}

#[test]
fn an_invitation_to_one_occurrence_is_still_an_invitation() {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:one@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261215T100000Z\r\nDTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
SUMMARY:Just this one\r\nORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/one.ics",
            None,
            raw.as_bytes(),
        )
        .unwrap();
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let one = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|occurrence| occurrence["title"] == "Just this one")
        .unwrap()
        .clone();
    assert_eq!(one["isInvitation"], true);
    let id: OccurrenceId = serde_json::from_value(one["id"].clone()).unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &id, "UTC").unwrap());
    assert_eq!(detail["organizer"]["email"], "chair@example.org");
    assert_eq!(detail["attendees"][0]["isMe"], true);
}

#[test]
fn a_zone_is_foreign_by_its_clock_not_its_name() {
    let f = fixture();
    // An Exchange-style TZID with a VTIMEZONE that keeps Berlin's rules.
    let corpus = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/ical-corpus/sogo-weekly-timed-series.ics"),
    )
    .unwrap();
    let start = corpus.find("BEGIN:VTIMEZONE").unwrap();
    // The fixture is CRLF, like the wire.
    let end = corpus.find("END:VTIMEZONE").unwrap() + "END:VTIMEZONE\r\n".len();
    let vtimezone =
        corpus[start..end].replace("TZID:Europe/Berlin", "TZID:W. Europe Standard Time");
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{vtimezone}\
BEGIN:VEVENT\r\nUID:exchange@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=W. Europe Standard Time:20261218T090000\r\n\
DTEND;TZID=W. Europe Standard Time:20261218T100000\r\n\
SUMMARY:Exchange\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    f.store
        .record_server_copy(f.cal, "/dav/calendars/me/work/x.ics", None, raw.as_bytes())
        .unwrap();
    let find = |zone: &str| {
        let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, zone)).unwrap());
        range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|occurrence| occurrence["title"] == "Exchange")
            .unwrap()
            .clone()
    };
    let at_home = find("Europe/Berlin");
    assert_eq!(at_home["start"]["zoneId"], "W. Europe Standard Time");
    assert_eq!(at_home["foreignZone"], false);
    assert_eq!(find("America/New_York")["foreignZone"], true);
}

#[test]
fn a_uid_stored_twice_is_not_guessed_at() {
    let mut f = fixture();
    // Mid-sync: the renamed resource is stored before the old one's
    // deletion.
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/zz-standup.ics",
            Some("\"2\""),
            STANDUP.as_bytes(),
        )
        .unwrap();
    let standup = id(f.cal, "standup@tca", None);
    let err = contract::delete_event(&mut f.store, &standup, Scope::All, "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    let err = contract::update_event(
        &mut f.store,
        &standup,
        &fields(Some("X"), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

#[test]
fn a_one_off_is_found_wherever_the_range_found_it() {
    let f = fixture();
    let raw = STANDUP
        .replace("standup@tca", "far@tca")
        .replace("20261214T09", "23001214T09");
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/far.ics",
            None,
            raw.as_bytes(),
        )
        .unwrap();
    let query = CalendarRangeQuery {
        from_date: "2300-12-14".into(),
        to_date: "2300-12-14".into(),
        ..week(f.cal, "Europe/Berlin")
    };
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    let found: OccurrenceId =
        serde_json::from_value(range["occurrences"][0]["id"].clone()).unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &found, "Europe/Berlin").unwrap());
    assert_eq!(
        detail["occurrence"]["start"]["local"],
        "2300-12-14T09:00:00"
    );
}

#[test]
fn a_newer_scoped_reply_outranks_an_older_failed_one() {
    let f = fixture();
    with_sogo_series(&f);
    let whole = Target {
        calendar: f.cal,
        href: SOGO_SERIES_HREF.into(),
        recurrence_id: String::new(),
    };
    pending::queue_reply(
        &f.store,
        &whole,
        "1885F7-6B1EBD00-5-27665E80",
        "mailto:me@example.org",
        "ACCEPTED",
    )
    .unwrap();
    let older = f.store.pending_changes().unwrap()[0].id;
    f.store.mark_conflict(older, "server-changed").unwrap();
    let scoped = Target {
        recurrence_id: "20261221T080000Z".into(),
        ..whole
    };
    pending::queue_reply(
        &f.store,
        &scoped,
        "1885F7-6B1EBD00-5-27665E80",
        "mailto:me@example.org",
        "DECLINED",
    )
    .unwrap();

    let uid = "1885F7-6B1EBD00-5-27665E80";
    let detail = |identity: &str| {
        json_of(contract::get_occurrence(&f.store, &id(f.cal, uid, Some(identity)), "UTC").unwrap())
    };
    let newer = detail("20261221T090000");
    assert_eq!(newer["replyState"], "pending");
    assert_eq!(newer["failedReply"], json!(null), "nothing to discard here");
    // The whole-Series Reply still speaks for the others.
    let others = detail("20261214T090000");
    assert_eq!(others["replyState"], "failed");
    assert_eq!(others["failedReply"], older.raw());
}

#[test]
fn a_discarded_failed_reply_leaves_the_servers_answer() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let invite = id(f.cal, "invite@tca", None);
    let detail = |store: &Store| {
        let detail = json_of(contract::get_occurrence(store, &invite, "UTC").unwrap());
        let me = detail["attendees"]
            .as_array()
            .unwrap()
            .iter()
            .find(|one| one["isMe"] == true)
            .unwrap()["partstat"]
            .clone();
        (detail["failedReply"].clone(), me)
    };
    let (none, stored) = detail(&f.store);
    assert_eq!(none, json!(null));
    assert_ne!(stored, "declined");

    contract::reply_event(
        &mut f.store,
        &invite,
        contract::Partstat::Declined,
        Scope::All,
        "UTC",
    )
    .unwrap();
    let change = f.store.pending_changes().unwrap()[0].id;
    assert_eq!(detail(&f.store), (json!(null), json!("declined")));
    f.store
        .mark_conflict(change, pending::REPLY_REFUSED)
        .unwrap();
    assert_eq!(detail(&f.store), (json!(change.raw()), json!("declined")));

    contract::discard_pending_change(&mut f.store, change.raw()).unwrap();
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
    assert_eq!(detail(&f.store), (json!(null), stored));
}

#[test]
fn discarding_a_failed_reply_never_drops_the_answer_that_replaced_it() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let invite = id(f.cal, "invite@tca", None);
    let answer = |store: &mut Store, partstat| {
        contract::reply_event(store, &invite, partstat, Scope::All, "UTC").unwrap();
        store.pending_changes().unwrap()[0].id
    };
    let failed = answer(&mut f.store, contract::Partstat::Declined);
    f.store
        .mark_conflict(failed, pending::REPLY_REFUSED)
        .unwrap();
    let newer = answer(&mut f.store, contract::Partstat::Accepted);
    assert_eq!(newer, failed, "it takes over the same change");

    let err = contract::discard_pending_change(&mut f.store, failed.raw()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    let left = f.store.pending_changes().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].intent["partstat"], "ACCEPTED");
}

#[test]
fn a_scoped_reply_to_an_invitation_without_a_primary_reads_as_pending() {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:two@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261215T100000Z\r\nDTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
SUMMARY:First\r\nORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:two@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261217T100000Z\r\nDTSTART:20261217T100000Z\r\nDTEND:20261217T110000Z\r\n\
SUMMARY:Second\r\nORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;CN=Second Me;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";
    let href = "/dav/calendars/me/work/two.ics";
    f.store
        .record_server_copy(f.cal, href, None, raw.as_bytes())
        .unwrap();
    let target = Target {
        calendar: f.cal,
        href: href.into(),
        recurrence_id: "20261217T100000Z".into(),
    };
    pending::queue_reply(
        &f.store,
        &target,
        "two@tca",
        "mailto:me@example.org",
        "ACCEPTED",
    )
    .unwrap();

    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let detail_of = |title: &str| {
        let one = range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|occurrence| occurrence["title"] == title)
            .unwrap();
        let id: OccurrenceId = serde_json::from_value(one["id"].clone()).unwrap();
        json_of(contract::get_occurrence(&f.store, &id, "UTC").unwrap())
    };
    let second = detail_of("Second");
    assert_eq!(second["replyState"], "pending");
    assert_eq!(second["attendees"][0]["name"], "Second Me");
    assert_eq!(detail_of("First")["replyState"], Value::Null);
}

#[test]
fn the_pending_list_reads_an_override_on_its_own_tzid() {
    let f = fixture();
    // A Berlin Series whose Override names its 09:00 Berlin Occurrence on
    // New York's clock.
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:berlin@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=Europe/Berlin:20261214T090000\r\nDTEND;TZID=Europe/Berlin:20261214T100000\r\n\
RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Berlin\r\nORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:berlin@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID;TZID=America/New_York:20261221T030000\r\n\
DTSTART;TZID=Europe/Berlin:20261221T100000\r\nDTEND;TZID=Europe/Berlin:20261221T110000\r\n\
SUMMARY:Berlin (moved)\r\nORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";
    let href = "/dav/calendars/me/work/berlin.ics";
    f.store
        .record_server_copy(f.cal, href, None, raw.as_bytes())
        .unwrap();
    let target = Target {
        calendar: f.cal,
        href: href.into(),
        recurrence_id: "20261221T030000".into(),
    };
    pending::queue_reply(
        &f.store,
        &target,
        "berlin@tca",
        "mailto:me@example.org",
        "ACCEPTED",
    )
    .unwrap();
    let listed = json_of(contract::list_pending_changes(&f.store).unwrap());
    assert_eq!(listed[0]["occurrenceId"]["recurrenceId"], "20261221T090000");
}

#[test]
fn dismissing_a_reverted_delete_leaves_a_later_server_deletion_standing() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    contract::delete_event(&mut f.store, &standup, Scope::All, "UTC").unwrap();
    let change = f.store.pending_changes().unwrap()[0].id;
    // A read-only Calendar reverted the Delete: the Event stands again.
    f.store.untombstone(f.cal, STANDUP_HREF).unwrap();
    f.store.mark_reverted(change).unwrap();
    // Later the server deleted it.
    f.store.record_server_deletion(f.cal, STANDUP_HREF).unwrap();

    contract::discard_pending_change(&mut f.store, change.raw()).unwrap();
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    assert!(!titles(&range).contains(&"Standup"));
    assert_eq!(
        json_of(contract::list_pending_changes(&f.store).unwrap()),
        json!([])
    );
}

#[test]
fn an_id_held_past_its_accounts_removal_never_names_a_newer_calendar() {
    let mut f = fixture();
    let old_account = f.store.accounts().unwrap()[0].id;
    let held = id(f.cal, "standup@tca", None);
    f.store.remove_account(old_account).unwrap();

    // The same Account added back, with the same Event: SQLite's plain
    // rowids would hand out the removed ids again.
    let account = f
        .store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me@example.org".into(),
            email_address: "Work".into(),
        })
        .unwrap();
    let cal = f
        .store
        .add_calendar(account, "/dav/calendars/me/work/", "Work")
        .unwrap();
    f.store
        .record_server_copy(cal, STANDUP_HREF, Some("\"1\""), STANDUP.as_bytes())
        .unwrap();

    assert_ne!(account, old_account);
    assert_ne!(cal, f.cal);
    let err = contract::get_occurrence(&f.store, &held, "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
}

fn fields(title: Option<&str>, location: Option<&str>, times: Option<(&str, &str)>) -> EventFields {
    EventFields {
        calendar_id: None,
        title: title.map(Into::into),
        location: location.map(Into::into),
        description: None,
        categories: None,
        class: None,
        transparency: None,
        start: times.map(|(start, _)| start.into()),
        end: times.map(|(_, end)| end.into()),
        reminders: None,
        recurrence: None,
        all_day: None,
        attendees: None,
    }
}

#[test]
fn update_event_moves_an_event_and_keeps_its_own_clock() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    // Told on the Display zone's clock (UTC); written back on Berlin's.
    let changes = fields(None, None, Some(("2026-12-15T10:30", "2026-12-15T11:00")));
    let result = json_of(
        contract::update_event(&mut f.store, &standup, &changes, Scope::All, "UTC").unwrap(),
    );
    let moved = &result["upserted"][0];
    assert_eq!(moved["start"]["local"], "2026-12-15T11:30:00");
    assert_eq!(moved["start"]["zoneId"], "Europe/Berlin");
    assert_eq!(moved["end"]["instantUtc"], "2026-12-15T11:00:00Z");
    assert_eq!(moved["pending"], true);

    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    let standup = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["title"] == "Standup")
        .unwrap();
    assert_eq!(standup["start"]["local"], "2026-12-15T11:30:00");
}

#[test]
fn create_event_accepts_an_all_day_date_span() {
    let mut f = fixture();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "Ana visiting",
        "allDay": true,
        "start": "2026-12-18",
        "end": "2026-12-21",
        "reminders": [15]
    }))
    .unwrap();
    let result = json_of(contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap());
    assert_eq!(result["upserted"][0]["allDay"], true);
    assert_eq!(result["upserted"][0]["start"], "2026-12-18");
    assert_eq!(result["upserted"][0]["end"], "2026-12-21");
    let id: OccurrenceId = serde_json::from_value(result["upserted"][0]["id"].clone()).unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &id, "UTC").unwrap());
    assert_eq!(detail["reminders"], json!([15]));
}

#[test]
fn all_day_reminders_fire_at_a_clock_time_before_or_on_the_day() {
    let mut f = fixture();
    // On the day at 09:00 is after the start; 1 day before at 09:00 is before it.
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "Trip",
        "allDay": true,
        "start": "2026-12-18",
        "end": "2026-12-21",
        "reminders": [-540, 900]
    }))
    .unwrap();
    let result = json_of(contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap());
    let uid = result["upserted"][0]["id"]["uid"].as_str().unwrap();
    let raw = String::from_utf8(
        f.store
            .local_event(f.cal, uid)
            .unwrap()
            .unwrap()
            .event
            .to_bytes(),
    )
    .unwrap();
    assert!(raw.contains("TRIGGER:PT540M\r\n"), "{raw}");
    assert!(raw.contains("TRIGGER:-PT900M\r\n"), "{raw}");
    let id: OccurrenceId = serde_json::from_value(result["upserted"][0]["id"].clone()).unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &id, "Europe/Berlin").unwrap());
    assert_eq!(detail["reminders"], json!([-540, 900]));

    let due = contract::get_due_reminders(
        &f.store,
        "2026-12-16T00:00:00Z",
        "2026-12-19T00:00:00Z",
        "Europe/Berlin",
    )
    .unwrap();
    let at: Vec<&str> = due.iter().map(|one| one.trigger_at.as_str()).collect();
    // 09:00 in Berlin is 08:00 UTC in December.
    assert_eq!(at, ["2026-12-17T08:00:00Z", "2026-12-18T08:00:00Z"]);
}

/// Tries to create an Event from `fields`, in the fixture's Calendar.
fn create_from(f: &mut Fixture, fields: Value) -> Result<MutationResult, ApiError> {
    let mut new = json!({ "calendarId": f.cal.raw(), "title": "New" });
    new.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    let new: NewEvent = serde_json::from_value(new).unwrap();
    contract::create_event(&mut f.store, &new, "Europe/Berlin")
}

#[test]
fn create_event_says_what_is_wrong_with_its_dates_or_repeat() {
    let mut f = fixture();
    let zoned = json!({
        "local": "2026-12-18T10:00:00",
        "zoneId": "Europe/Berlin",
        "instantUtc": "2026-12-18T09:00:00Z"
    });
    let all_day = |start: Value, end: Value| json!({"allDay": true, "start": start, "end": end});
    let repeating = |mut event: Value, interval: u32, until: &str| {
        event["recurrence"] = json!({
            "freq": "daily",
            "interval": interval,
            "end": { "kind": "until", "date": until }
        });
        event
    };
    let days = || all_day(json!("2026-12-18"), json!("2026-12-19"));
    // 23:30 UTC on the 17th, half past midnight on the 18th in Berlin.
    let night = || {
        json!({
            "start": {"local": "2026-12-18T00:30:00", "zoneId": "Europe/Berlin",
                      "instantUtc": "2026-12-17T23:30:00Z"},
            "end": {"local": "2026-12-18T01:00:00", "zoneId": "Europe/Berlin",
                    "instantUtc": "2026-12-18T00:00:00Z"}
        })
    };
    let needs_dates = "an All-day Event needs DATE endpoints";
    let ends_late = "an All-day Event's end must be after its start";
    let ends_early = "the repeat can't end before it starts";
    for (fields, message, field) in [
        (
            all_day(zoned.clone(), json!("2026-12-19")),
            needs_dates,
            None,
        ),
        (all_day(json!("2026-12-18"), zoned), needs_dates, None),
        (
            all_day(json!("20261218"), json!("2026-12-19")),
            "\"20261218\" is not a YYYY-MM-DD date",
            None,
        ),
        (
            all_day(json!("2026-12-18"), json!("soon")),
            "\"soon\" is not a YYYY-MM-DD date",
            None,
        ),
        (
            all_day(json!("2026-12-18"), json!("2026-12-18")),
            ends_late,
            None,
        ),
        (
            repeating(days(), 1, "2026-12-17"),
            ends_early,
            Some(ErrorField::Until),
        ),
        (
            repeating(night(), 1, "2026-12-17"),
            ends_early,
            Some(ErrorField::Until),
        ),
        (
            repeating(days(), 0, "2026-12-20"),
            "a repeat interval is between 1 and 99",
            Some(ErrorField::Interval),
        ),
    ] {
        let err = create_from(&mut f, fields.clone()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{fields}");
        assert_eq!(
            (err.message.as_str(), err.field),
            (message, field),
            "{fields}"
        );
    }
    assert!(f.store.pending_changes().unwrap().is_empty());

    // Ending on the day it starts is one Occurrence, not an error.
    for fields in [
        repeating(days(), 1, "2026-12-18"),
        repeating(night(), 1, "2026-12-18"),
    ] {
        let created = create_from(&mut f, fields.clone()).unwrap();
        assert_eq!(created.upserted.len(), 1, "{fields}");
    }
}

#[test]
fn create_event_writes_the_texts_and_markers_of_an_all_day_event() {
    let mut f = fixture();
    let created = create_from(
        &mut f,
        json!({
            "allDay": true, "start": "2026-12-18", "end": "2026-12-20",
            "title": "  Trip ", "location": "Lisbon", "description": " Pack light \n",
            "categories": [" Travel "], "class": "private", "transparency": "free"
        }),
    )
    .unwrap();
    assert_eq!(created.upserted.len(), 1);
    let raw = f.store.pending_changes().unwrap();
    let href = raw[0].target.href.clone();
    let raw = f.store.server_copy(f.cal, &href).unwrap().unwrap().raw;
    let text = String::from_utf8(raw).unwrap();
    for line in [
        "DTSTART;VALUE=DATE:20261218",
        "DTEND;VALUE=DATE:20261220",
        "SUMMARY:Trip",
        "LOCATION:Lisbon",
        "DESCRIPTION:Pack light",
        "CATEGORIES:Travel",
        "CLASS:PRIVATE",
        "TRANSP:TRANSPARENT",
    ] {
        assert!(
            text.contains(&format!("\r\n{line}\r\n")),
            "{line} in {text}"
        );
    }

    // Busy is what an Event is without a TRANSP line, so none is written.
    create_from(
        &mut f,
        json!({"allDay": true, "start": "2026-12-18", "end": "2026-12-19",
               "title": "Busy", "transparency": "busy"}),
    )
    .unwrap();
    let href = &f.store.pending_changes().unwrap()[1].target.href;
    let raw = f.store.server_copy(f.cal, href).unwrap().unwrap().raw;
    let text = String::from_utf8(raw).unwrap();
    assert!(text.contains("SUMMARY:Busy"), "{text}");
    assert!(!text.contains("TRANSP"), "{text}");
}

#[test]
fn create_event_rejects_a_blank_all_day_title() {
    let mut f = fixture();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "   ",
        "allDay": true,
        "start": "2026-12-18",
        "end": "2026-12-19"
    }))
    .unwrap();
    assert_eq!(
        contract::create_event(&mut f.store, &new, "UTC")
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
    assert!(f.store.pending_changes().unwrap().is_empty());
}

#[test]
fn create_event_preserves_second_pass_endpoints() {
    let mut f = fixture();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "Fold",
        "start": {"local":"2026-10-25T02:30:00","zoneId":"Europe/Berlin","instantUtc":"2026-10-25T01:30:00Z"},
        "end": {"local":"2026-10-25T02:45:00","zoneId":"Europe/Berlin","instantUtc":"2026-10-25T01:45:00Z"}
    }))
    .unwrap();
    let result = json_of(contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap());
    assert_eq!(
        result["upserted"][0]["start"]["instantUtc"],
        "2026-10-25T01:30:00Z"
    );
    assert_eq!(
        result["upserted"][0]["end"]["instantUtc"],
        "2026-10-25T01:45:00Z"
    );
}

#[test]
fn create_event_preserves_each_pass_independently() {
    let mut f = fixture();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "Fold",
        "start": {"local":"2026-10-25T02:15:00","zoneId":"Europe/Berlin","instantUtc":"2026-10-25T00:15:00Z"},
        "end": {"local":"2026-10-25T02:15:00","zoneId":"Europe/Berlin","instantUtc":"2026-10-25T01:15:00Z"}
    })).unwrap();
    let result = json_of(contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap());
    assert_eq!(
        result["upserted"][0]["start"]["instantUtc"],
        "2026-10-25T00:15:00Z"
    );
    assert_eq!(
        result["upserted"][0]["end"]["instantUtc"],
        "2026-10-25T01:15:00Z"
    );
    let uid = result["upserted"][0]["id"]["uid"].as_str().unwrap();
    let event = f.store.local_event(f.cal, uid).unwrap().unwrap();
    let raw = String::from_utf8(event.event.to_bytes()).unwrap();
    assert!(
        raw.contains("DTSTART;TZID=Europe/Berlin:20261025T021500"),
        "{raw}"
    );
    assert!(raw.contains("DTEND:20261025T011500Z"), "{raw}");
}

#[test]
fn create_event_includes_a_resolvable_display_timezone() {
    let mut f = fixture();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "DST",
        "start": "2026-10-24T12:00",
        "end": "2026-10-26T12:00"
    }))
    .unwrap();
    let result = json_of(contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap());
    assert_eq!(
        result["upserted"][0]["start"]["instantUtc"],
        "2026-10-24T10:00:00Z"
    );
    assert_eq!(
        result["upserted"][0]["end"]["instantUtc"],
        "2026-10-26T11:00:00Z"
    );
    let uid = result["upserted"][0]["id"]["uid"].as_str().unwrap();
    let event = f.store.local_event(f.cal, uid).unwrap().unwrap();
    let raw = String::from_utf8(event.event.to_bytes()).unwrap();
    assert!(raw.contains("BEGIN:VTIMEZONE"), "{raw}");
    assert!(raw.contains("TZID:Europe/Berlin"), "{raw}");
    // Summer time in force at the start, and its end within the Event.
    assert!(raw.contains("BEGIN:DAYLIGHT\r\nDTSTART:20260329T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\n"), "{raw}");
    assert!(raw.contains("BEGIN:STANDARD\r\nDTSTART:20261025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\n"), "{raw}");
    let reread = tca_core::ical::EventResource::parse(raw.clone()).unwrap();
    assert_eq!(reread.to_bytes(), raw.as_bytes());
}

#[test]
fn a_series_cannot_be_shifted_to_an_unrepresentable_second_pass_start() {
    let mut f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\n\
        UID:fold-series@tca\r\nDTSTAMP:20261001T000000Z\r\n\
        DTSTART;TZID=Europe/Berlin:20261025T021500\r\n\
        DTEND;TZID=Europe/Berlin:20261025T033000\r\n\
        RRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Fold\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/fold.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    let changes: EventFields = serde_json::from_value(json!({
        "start": {"local":"2026-10-25T02:15:00","zoneId":"Europe/Berlin","instantUtc":"2026-10-25T01:15:00Z"},
        "end": {"local":"2026-10-25T03:30:00","zoneId":"Europe/Berlin","instantUtc":"2026-10-25T02:30:00Z"}
    })).unwrap();
    let error = contract::update_event(
        &mut f.store,
        &id(f.cal, "fold-series@tca", Some("20261025T021500")),
        &changes,
        Scope::All,
        "Europe/Berlin",
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Validation);
    assert!(f.store.pending_changes().unwrap().is_empty());
}

#[test]
fn update_all_day_end_preserves_dates_across_display_zones() {
    let mut f = fixture();
    let event = id(f.cal, "allday@tca", None);
    let changes = fields(None, None, Some(("2026-12-17", "2026-12-20")));
    contract::update_event(
        &mut f.store,
        &event,
        &changes,
        Scope::All,
        "America/New_York",
    )
    .unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &event, "Pacific/Auckland").unwrap());
    assert_eq!(detail["occurrence"]["start"], "2026-12-17");
    assert_eq!(detail["occurrence"]["end"], "2026-12-20");
}

#[test]
fn update_all_day_end_validates_dates_and_handles_an_implicit_one_day_end() {
    let mut f = fixture();
    let raw = ALL_DAY.replace("DTEND;VALUE=DATE:20261218\r\n", "");
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/allday.ics",
            Some("\"2\""),
            raw.as_bytes(),
        )
        .unwrap();
    let event = id(f.cal, "allday@tca", None);
    for (start, end) in [
        ("2026-12-17", "2026-12-17"),
        ("2026-12-17", "2026-12-16"),
        ("2026-12-17T00:00", "2026-12-19T00:00"),
    ] {
        let error = contract::update_event(
            &mut f.store,
            &event,
            &fields(None, None, Some((start, end))),
            Scope::All,
            "UTC",
        )
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Validation);
    }
    assert!(f.store.pending_changes().unwrap().is_empty());
    contract::update_event(
        &mut f.store,
        &event,
        &fields(None, None, Some(("2026-12-17", "2026-12-19"))),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &event, "UTC").unwrap());
    assert_eq!(detail["occurrence"]["end"], "2026-12-19");
}

#[test]
fn update_all_day_series_end_respects_edit_scope() {
    for (scope, expected) in [
        (Scope::ThisOne, ["2026-12-18", "2026-12-26", "2027-01-01"]),
        (
            Scope::ThisAndFollowing,
            ["2026-12-18", "2026-12-26", "2027-01-02"],
        ),
        (Scope::All, ["2026-12-19", "2026-12-26", "2027-01-02"]),
    ] {
        let mut f = fixture();
        let raw = ALL_DAY.replace(
            "SUMMARY:Offsite",
            "RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Offsite",
        );
        f.store
            .record_server_copy(
                f.cal,
                "/dav/calendars/me/work/allday.ics",
                Some("\"2\""),
                raw.as_bytes(),
            )
            .unwrap();
        let occurrence = id(f.cal, "allday@tca", Some("20261224"));
        contract::update_event(
            &mut f.store,
            &occurrence,
            &fields(None, None, Some(("2026-12-24", "2026-12-26"))),
            scope,
            "America/New_York",
        )
        .unwrap();
        let query = CalendarRangeQuery {
            from_date: "2026-12-17".into(),
            to_date: "2027-01-03".into(),
            calendar_ids: vec![f.cal.raw()],
            display_zone: "Pacific/Auckland".into(),
        };
        let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
        let ends: Vec<_> = range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["title"] == "Offsite")
            .map(|event| event["end"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ends, expected);
    }
}

#[test]
fn all_day_series_end_edit_preserves_date_duration_for_matching_overrides() {
    let mut f = fixture();
    let raw = ALL_DAY
        .replace("DTEND;VALUE=DATE:20261218", "DURATION:P1D")
        .replace(
            "SUMMARY:Offsite",
            "RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Offsite",
        )
        .replace(
            "END:VCALENDAR",
            "BEGIN:VEVENT\r\n\
             UID:allday@tca\r\n\
             DTSTAMP:20261201T000000Z\r\n\
             RECURRENCE-ID;VALUE=DATE:20261224\r\n\
             DTSTART;VALUE=DATE:20261224\r\n\
             DURATION:P1D\r\n\
             SUMMARY:Offsite\r\n\
             END:VEVENT\r\n\
             END:VCALENDAR",
        );
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/allday.ics",
            Some("\"2\""),
            raw.as_bytes(),
        )
        .unwrap();
    contract::update_event(
        &mut f.store,
        &id(f.cal, "allday@tca", Some("20261224")),
        &fields(None, None, Some(("2026-12-24", "2026-12-26"))),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let event = f.store.local_event(f.cal, "allday@tca").unwrap().unwrap();
    let raw = String::from_utf8(event.event.to_bytes()).unwrap();
    assert_eq!(raw.matches("DURATION:P2D").count(), 2);
}

#[test]
fn all_day_series_end_edit_extends_implicit_one_day_overrides() {
    let mut f = fixture();
    let raw = ALL_DAY
        .replace("DTEND;VALUE=DATE:20261218\r\n", "")
        .replace(
            "SUMMARY:Offsite",
            "RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Offsite",
        )
        .replace(
            "END:VCALENDAR",
            "BEGIN:VEVENT\r\n\
            UID:allday@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            RECURRENCE-ID;VALUE=DATE:20261224\r\nDTSTART;VALUE=DATE:20261224\r\n\
            SUMMARY:Offsite\r\nEND:VEVENT\r\nEND:VCALENDAR",
        );
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/allday.ics",
            Some("\"2\""),
            raw.as_bytes(),
        )
        .unwrap();
    contract::update_event(
        &mut f.store,
        &id(f.cal, "allday@tca", Some("20261224")),
        &fields(None, None, Some(("2026-12-24", "2026-12-26"))),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let event = f.store.local_event(f.cal, "allday@tca").unwrap().unwrap();
    let raw = String::from_utf8(event.event.to_bytes()).unwrap();
    assert_eq!(raw.matches("DURATION:P2D").count(), 2, "{raw}");
}

#[test]
fn pending_date_and_timed_edits_do_not_apply_to_a_changed_event_type() {
    use tca_core::{ical::EventResource, intent::Intent};

    fn assert_canonical(event: &EventResource) {
        let written = event.to_bytes();
        assert_eq!(EventResource::parse(&written).unwrap().to_bytes(), written);
    }

    let start = "2026-12-17T00:00:00Z"
        .parse::<jiff::Timestamp>()
        .unwrap()
        .as_second();
    let end = "2026-12-19T00:00:00Z"
        .parse::<jiff::Timestamp>()
        .unwrap()
        .as_second();
    let old_timed =
        Intent::from_stored("edit", &json!({"v": 1, "start": start, "end": end})).unwrap();
    let mut all_day = EventResource::parse(
        ALL_DAY.replace("DTEND;VALUE=DATE:20261218", "DTEND;VALUE=DATE:20261219"),
    )
    .unwrap();
    assert!(old_timed.replay_over(&mut all_day).is_err());

    let date_edit = Intent::from_stored(
        "edit",
        &json!({"v": 1, "start": start, "end": end, "all_day": true}),
    )
    .unwrap();
    let mut timed = EventResource::parse(STANDUP).unwrap();
    assert!(date_edit.replay_over(&mut timed).is_err());

    let with_reminder = Intent::from_stored(
        "edit",
        &json!({"v": 1, "start": start, "end": end, "all_day": true, "reminders": [15]}),
    )
    .unwrap();
    with_reminder.replay_over(&mut all_day).unwrap();
    assert_canonical(&all_day);

    let class_edit = Intent::from_stored("edit", &json!({"v": 5, "class": "private"})).unwrap();
    let mut standup = EventResource::parse(STANDUP).unwrap();
    class_edit.replay_over(&mut standup).unwrap();
    assert_canonical(&standup);

    let split = Intent::from_stored(
        "split",
        &json!({
            "v": 1, "at": "20261217", "uid": "tail@tca", "href": "/tail.ics",
            "start": start, "end": end, "all_day": true, "reminders": [15]
        }),
    )
    .unwrap();
    let (_, stored) = split.to_stored();
    assert_eq!(stored["v"], 2);
    assert_eq!(stored["all_day"], true);
    assert_eq!(stored["reminders"], json!([15]));
    assert!(Intent::from_stored("split", &stored).is_some());
    for (kind, extra) in [
        ("edit", json!({})),
        ("override", json!({"recurrence_id": "20261217"})),
        (
            "move",
            json!({"calendar_id": 2, "href": "/target.ics", "uid": "event@tca"}),
        ),
    ] {
        let mut payload = extra;
        payload["v"] = json!(1);
        payload["start"] = json!(start);
        payload["end"] = json!(end);
        payload["all_day"] = json!(true);
        let intent = Intent::from_stored(kind, &payload).unwrap();
        let (_, serialized) = intent.to_stored();
        assert_eq!(serialized["v"], 2, "{kind}");
        assert!(Intent::from_stored(kind, &serialized).is_some(), "{kind}");
    }
}

#[test]
fn create_event_queues_a_new_event_that_shows_at_once() {
    let mut f = fixture();
    let new = NewEvent {
        categories: None,
        class: None,
        transparency: None,
        calendar_id: f.cal.raw(),
        title: "Lunch, with Ana".into(),
        location: Some("Café Lotte".into()),
        description: None,
        all_day: false,
        start: "2026-12-18T13:00".into(),
        end: "2026-12-18T14:00".into(),
        reminders: None,
        recurrence: None,
        attendees: vec![],
    };
    let result = json_of(contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap());
    assert!(result.get("changeId").is_none());
    let lunch = &result["upserted"][0];
    assert_eq!(lunch["title"], "Lunch, with Ana");
    assert_eq!(lunch["start"]["instantUtc"], "2026-12-18T12:00:00Z");
    assert_eq!(lunch["end"]["instantUtc"], "2026-12-18T13:00:00Z");
    assert_eq!(lunch["pending"], true);

    let id: OccurrenceId = serde_json::from_value(lunch["id"].clone()).unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &id, "Europe/Berlin").unwrap());
    assert_eq!(detail["location"], "Café Lotte");
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    assert!(titles(&range).contains(&"Lunch, with Ana"));
}

#[test]
fn create_event_validates_before_queueing_anything() {
    let mut f = fixture();
    let new = |title: &str, start: &str, end: &str, calendar_id: i64| NewEvent {
        categories: None,
        class: None,
        transparency: None,
        calendar_id,
        title: title.into(),
        location: None,
        description: None,
        all_day: false,
        start: start.into(),
        end: end.into(),
        reminders: None,
        recurrence: None,
        attendees: vec![],
    };
    let cal = f.cal.raw();
    for (bad, kind) in [
        (
            new(" ", "2026-12-18T13:00", "2026-12-18T14:00", cal),
            ErrorKind::Validation,
        ),
        (
            new("X", "2026-12-18T14:00", "2026-12-18T13:00", cal),
            ErrorKind::Validation,
        ),
        (
            new("X", "fri 13:00", "2026-12-18T14:00", cal),
            ErrorKind::Validation,
        ),
        (
            new("X", "2026-12-18T13:00", "2026-12-18T14:00", 999),
            ErrorKind::NotFound,
        ),
    ] {
        let err = contract::create_event(&mut f.store, &bad, "UTC").unwrap_err();
        assert_eq!(err.kind, kind);
    }
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

#[test]
fn update_event_sets_and_clears_the_location() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    contract::update_event(
        &mut f.store,
        &standup,
        &fields(None, Some("Room 1"), None),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &standup, "UTC").unwrap());
    assert_eq!(detail["location"], "Room 1");
    contract::update_event(
        &mut f.store,
        &standup,
        &fields(None, Some(""), None),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &standup, "UTC").unwrap());
    assert_eq!(detail["location"], Value::Null);
}

#[test]
fn update_event_sets_changes_and_clears_the_description() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    let edit = |f: &mut Fixture, text: &str| {
        contract::update_event(
            &mut f.store,
            &standup,
            &EventFields {
                description: Some(text.into()),
                ..EventFields::default()
            },
            Scope::All,
            "UTC",
        )
    };
    let detail =
        |f: &Fixture| json_of(contract::get_occurrence(&f.store, &standup, "UTC").unwrap());
    let card = |f: &Fixture| {
        let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
        range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|one| one["id"]["uid"] == "standup@tca")
            .cloned()
            .unwrap()
    };
    edit(&mut f, "Agenda, one; two\\three\nnext line").unwrap();
    assert_eq!(
        detail(&f)["description"],
        "Agenda, one; two\\three\nnext line"
    );
    assert_eq!(
        card(&f)["description"],
        "Agenda, one; two\\three\nnext line"
    );
    edit(&mut f, "Changed").unwrap();
    assert_eq!(detail(&f)["description"], "Changed");
    edit(&mut f, "").unwrap();
    assert_eq!(detail(&f)["description"], Value::Null);
    assert_eq!(card(&f)["description"], Value::Null);
}

#[test]
fn create_event_writes_a_description_and_skips_an_empty_one() {
    let mut f = fixture();
    let new = NewEvent {
        categories: None,
        class: None,
        transparency: None,
        calendar_id: f.cal.raw(),
        title: "Kickoff".into(),
        location: None,
        description: Some("Agenda:\n- one\n- two".into()),
        all_day: false,
        start: "2026-12-18T13:00".into(),
        end: "2026-12-18T14:00".into(),
        reminders: None,
        recurrence: None,
        attendees: vec![],
    };
    let created = contract::create_event(&mut f.store, &new, "UTC").unwrap();
    let id = created.upserted[0].id.clone();
    let detail = json_of(contract::get_occurrence(&f.store, &id, "UTC").unwrap());
    assert_eq!(detail["description"], "Agenda:\n- one\n- two");

    // Whitespace-only is empty: no DESCRIPTION line is written.
    let blank = NewEvent {
        categories: None,
        title: "Blank".into(),
        description: Some("   ".into()),
        ..new
    };
    let created = contract::create_event(&mut f.store, &blank, "UTC").unwrap();
    let id = created.upserted[0].id.clone();
    let detail = json_of(contract::get_occurrence(&f.store, &id, "UTC").unwrap());
    assert_eq!(detail["description"], Value::Null);

    // The All-day branch trims exactly like the timed one.
    let all_day = NewEvent {
        categories: None,
        class: None,
        transparency: None,
        calendar_id: f.cal.raw(),
        title: "Trip".into(),
        location: None,
        description: Some("  Pack, then go  ".into()),
        all_day: true,
        start: "2026-12-18".into(),
        end: "2026-12-19".into(),
        reminders: None,
        recurrence: None,
        attendees: vec![],
    };
    let created = contract::create_event(&mut f.store, &all_day, "UTC").unwrap();
    let id = created.upserted[0].id.clone();
    let detail = json_of(contract::get_occurrence(&f.store, &id, "UTC").unwrap());
    assert_eq!(detail["description"], "Pack, then go");
    let blank = NewEvent {
        categories: None,
        title: "Blank trip".into(),
        description: Some("   ".into()),
        ..all_day
    };
    let created = contract::create_event(&mut f.store, &blank, "UTC").unwrap();
    let id = created.upserted[0].id.clone();
    let detail = json_of(contract::get_occurrence(&f.store, &id, "UTC").unwrap());
    assert_eq!(detail["description"], Value::Null);
}

#[test]
fn a_description_only_edit_is_not_a_reminder_only_edit() {
    let mut f = fixture();
    // An Invitation allows Reminder-only changes, never a field edit.
    let invite = id(f.cal, "invite@tca", None);
    let err = contract::update_event(
        &mut f.store,
        &invite,
        &EventFields {
            description: Some("Mine".into()),
            ..EventFields::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
}

#[test]
fn this_one_description_edit_leaves_the_rest_of_the_series_alone() {
    let mut f = fixture();
    let read = |f: &Fixture, recurrence: Option<&str>| {
        let occurrence = id(f.cal, "weekly@tca", recurrence);
        json_of(contract::get_occurrence(&f.store, &occurrence, "UTC").unwrap())["description"]
            .clone()
    };
    contract::update_event(
        &mut f.store,
        &id(f.cal, "weekly@tca", Some("20261229T100000Z")),
        &EventFields {
            description: Some("Only this".into()),
            ..EventFields::default()
        },
        Scope::ThisOne,
        "UTC",
    )
    .unwrap();
    assert_eq!(read(&f, Some("20261229T100000Z")), "Only this");
    assert_eq!(read(&f, Some("20270105T100000Z")), Value::Null);
    assert_eq!(read(&f, Some("20261222T100000Z")), Value::Null);
    assert_eq!(read(&f, Some("20261215T100000Z")), Value::Null);
}

#[test]
fn all_description_edits_follow_the_override_rule() {
    let mut f = fixture();
    let read = |f: &Fixture, recurrence: Option<&str>| {
        let occurrence = id(f.cal, "weekly@tca", recurrence);
        json_of(contract::get_occurrence(&f.store, &occurrence, "UTC").unwrap())["description"]
            .clone()
    };
    let edit_all = |f: &mut Fixture, text: &str| {
        contract::update_event(
            &mut f.store,
            &id(f.cal, "weekly@tca", None),
            &EventFields {
                description: Some(text.into()),
                ..EventFields::default()
            },
            Scope::All,
            "UTC",
        )
        .unwrap()
    };
    edit_all(&mut f, "Series");
    // The Override takes the same text as its own line.
    contract::update_event(
        &mut f.store,
        &id(f.cal, "weekly@tca", Some("20261222T100000Z")),
        &EventFields {
            description: Some("Series".into()),
            ..EventFields::default()
        },
        Scope::ThisOne,
        "UTC",
    )
    .unwrap();
    // An Override that still carries the old text follows the Primary...
    edit_all(&mut f, "Next");
    assert_eq!(read(&f, Some("20261222T100000Z")), "Next");
    // ...while one that changed it individually keeps its own.
    contract::update_event(
        &mut f.store,
        &id(f.cal, "weekly@tca", Some("20261222T100000Z")),
        &EventFields {
            description: Some("Mine".into()),
            ..EventFields::default()
        },
        Scope::ThisOne,
        "UTC",
    )
    .unwrap();
    edit_all(&mut f, "Last");
    assert_eq!(read(&f, Some("20261222T100000Z")), "Mine");
    assert_eq!(read(&f, Some("20261229T100000Z")), "Last");
}

#[test]
fn update_event_round_trips_categories_at_every_scope() {
    let mut f = fixture();
    let read = |f: &Fixture, recurrence: Option<&str>| {
        let occurrence = id(f.cal, "weekly@tca", recurrence);
        let detail = contract::get_occurrence(&f.store, &occurrence, "UTC")
            .unwrap_or_else(|err| panic!("{recurrence:?}: {err:?}"));
        json_of(detail)["occurrence"]["categories"].clone()
    };
    let edit = |f: &mut Fixture, recurrence: Option<&str>, scope: Scope, list: &[&str]| {
        contract::update_event(
            &mut f.store,
            &id(f.cal, "weekly@tca", recurrence),
            &EventFields {
                categories: Some(list.iter().map(|one| one.to_string()).collect()),
                ..EventFields::default()
            },
            scope,
            "UTC",
        )
    };
    assert_eq!(read(&f, Some("20261215T100000Z")), json!([]));
    edit(&mut f, None, Scope::All, &["Work", "Private"]).unwrap();
    assert_eq!(
        read(&f, Some("20261215T100000Z")),
        json!(["Work", "Private"])
    );
    // An Override without its own line mirrors the Series.
    assert_eq!(
        read(&f, Some("20261222T100000Z")),
        json!(["Work", "Private"])
    );
    // This one writes the Override alone.
    edit(&mut f, Some("20261222T100000Z"), Scope::ThisOne, &["Mine"]).unwrap();
    assert_eq!(read(&f, Some("20261222T100000Z")), json!(["Mine"]));
    assert_eq!(
        read(&f, Some("20261215T100000Z")),
        json!(["Work", "Private"])
    );
    // This and following cuts the Series: the tail starts tagged.
    edit(
        &mut f,
        Some("20261229T100000Z"),
        Scope::ThisAndFollowing,
        &["Tail"],
    )
    .unwrap();
    assert_eq!(read(&f, Some("20261222T100000Z")), json!(["Mine"]));
    assert_eq!(
        read(&f, Some("20261215T100000Z")),
        json!(["Work", "Private"])
    );
    let range = json_of(
        contract::get_calendar_range(
            &f.store,
            &CalendarRangeQuery {
                from_date: "2026-12-14".into(),
                to_date: "2027-01-10".into(),
                calendar_ids: vec![f.cal.raw()],
                display_zone: "UTC".into(),
            },
        )
        .unwrap(),
    );
    assert!(
        range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .any(|one| one["categories"] == json!(["Tail"])),
        "{range}"
    );
}

#[test]
fn an_all_categories_edit_follows_mirroring_overrides_only() {
    let mut f = fixture();
    let read = |f: &Fixture, recurrence: Option<&str>| {
        let occurrence = id(f.cal, "weekly@tca", recurrence);
        json_of(contract::get_occurrence(&f.store, &occurrence, "UTC").unwrap())["occurrence"]
            ["categories"]
            .clone()
    };
    let edit_all = |f: &mut Fixture, list: &[&str]| {
        contract::update_event(
            &mut f.store,
            &id(f.cal, "weekly@tca", None),
            &EventFields {
                categories: Some(list.iter().map(|one| one.to_string()).collect()),
                ..EventFields::default()
            },
            Scope::All,
            "UTC",
        )
        .unwrap()
    };
    edit_all(&mut f, &["Series"]);
    // The Override writes the same list as its own line.
    contract::update_event(
        &mut f.store,
        &id(f.cal, "weekly@tca", Some("20261222T100000Z")),
        &EventFields {
            categories: Some(vec!["Series".into()]),
            ..EventFields::default()
        },
        Scope::ThisOne,
        "UTC",
    )
    .unwrap();
    edit_all(&mut f, &["Next"]);
    assert_eq!(read(&f, Some("20261222T100000Z")), json!(["Next"]));
    // One that changed its own list keeps it through the next "all".
    contract::update_event(
        &mut f.store,
        &id(f.cal, "weekly@tca", Some("20261222T100000Z")),
        &EventFields {
            categories: Some(vec!["Mine".into()]),
            ..EventFields::default()
        },
        Scope::ThisOne,
        "UTC",
    )
    .unwrap();
    edit_all(&mut f, &["Last"]);
    assert_eq!(read(&f, Some("20261222T100000Z")), json!(["Mine"]));
    assert_eq!(read(&f, Some("20261215T100000Z")), json!(["Last"]));
}

#[test]
fn clearing_an_overrides_categories_keeps_it_cleared() {
    let mut f = fixture();
    let read = |f: &Fixture, recurrence: &str| {
        let occurrence = id(f.cal, "weekly@tca", Some(recurrence));
        json_of(contract::get_occurrence(&f.store, &occurrence, "UTC").unwrap())["occurrence"]
            ["categories"]
            .clone()
    };
    contract::update_event(
        &mut f.store,
        &id(f.cal, "weekly@tca", None),
        &EventFields {
            categories: Some(vec!["Series".into()]),
            ..EventFields::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    contract::update_event(
        &mut f.store,
        &id(f.cal, "weekly@tca", Some("20261222T100000Z")),
        &EventFields {
            categories: Some(vec![]),
            ..EventFields::default()
        },
        Scope::ThisOne,
        "UTC",
    )
    .unwrap();
    assert_eq!(read(&f, "20261222T100000Z"), json!([]));
    assert_eq!(read(&f, "20261215T100000Z"), json!(["Series"]));
}

#[test]
fn clearing_categories_removes_the_property_and_refuses_read_only_events() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    let detail = json_of(contract::get_occurrence(&f.store, &standup, "UTC").unwrap());
    assert_eq!(detail["occurrence"]["categories"], json!([]));
    contract::update_event(
        &mut f.store,
        &standup,
        &EventFields {
            categories: Some(vec!["Work".into()]),
            ..EventFields::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &standup, "UTC").unwrap());
    assert_eq!(detail["occurrence"]["categories"], json!(["Work"]));
    // Known Categories come from stored resources (a pending edit lands on
    // the read path only until its push writes the resource).
    let tagged = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:tagged@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Tagged\r\n\
CATEGORIES:Work,Private\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/tagged.ics",
            None,
            tagged.as_bytes(),
        )
        .unwrap();
    assert_eq!(
        f.store.known_categories().unwrap(),
        vec!["Private".to_owned(), "Work".to_owned()]
    );
    contract::update_event(
        &mut f.store,
        &standup,
        &EventFields {
            categories: Some(vec![]),
            ..EventFields::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &standup, "UTC").unwrap());
    assert_eq!(detail["occurrence"]["categories"], json!([]));

    // An Invitation shows but refuses a field edit.
    let invite = id(f.cal, "invite@tca", None);
    let err = contract::update_event(
        &mut f.store,
        &invite,
        &EventFields {
            categories: Some(vec!["Mine".into()]),
            ..EventFields::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
}

#[test]
fn occurrence_class_reads_case_aside_and_marks_unknown_values() {
    let f = fixture();
    let event = |uid: &str, extra: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:{uid}@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:{uid}\r\n\
             {extra}END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    };
    for (name, extra) in [
        ("plain", ""),
        ("upper", "CLASS:PRIVATE\r\n"),
        ("lower", "class:private\r\n"),
        ("known", "CLASS:CONFIDENTIAL\r\n"),
        ("unknown", "CLASS:SECRET\r\n"),
    ] {
        f.store
            .record_server_copy(
                f.cal,
                &format!("/dav/calendars/me/work/{name}.ics"),
                None,
                event(name, extra).as_bytes(),
            )
            .unwrap();
    }
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let class_of = |uid: &str| {
        range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|one| one["id"]["uid"] == json!(format!("{uid}@tca")))
            .unwrap_or_else(|| panic!("{uid} in {range}"))["class"]
            .clone()
    };
    // An absent CLASS is public; the property's spelling never matters.
    assert_eq!(class_of("plain"), json!("public"));
    assert_eq!(class_of("upper"), json!("private"));
    assert_eq!(class_of("lower"), json!("private"));
    assert_eq!(class_of("known"), json!("confidential"));
    // An unrecognised value is not known to be public.
    assert_eq!(class_of("unknown"), json!("confidential"));
}

#[test]
fn an_occurrence_inherits_the_series_class_unless_its_override_writes_one() {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
               BEGIN:VEVENT\r\nUID:private@tca\r\nDTSTAMP:20261201T000000Z\r\n\
               DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
               RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Secret\r\nCLASS:CONFIDENTIAL\r\n\
               END:VEVENT\r\n\
               BEGIN:VEVENT\r\nUID:private@tca\r\nDTSTAMP:20261201T000000Z\r\n\
               RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\n\
               DTEND:20261222T110000Z\r\nSUMMARY:Secret\r\nCLASS:PUBLIC\r\n\
               END:VEVENT\r\n\
               END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/private.ics",
            None,
            raw.as_bytes(),
        )
        .unwrap();
    let class_of = |recurrence_id: Option<&str>| {
        let detail = json_of(
            contract::get_occurrence(&f.store, &id(f.cal, "private@tca", recurrence_id), "UTC")
                .unwrap(),
        );
        detail["occurrence"]["class"].clone()
    };
    // The Override writes PUBLIC, so it is public; its sibling inherits.
    assert_eq!(class_of(Some("20261222T100000Z")), json!("public"));
    assert_eq!(class_of(Some("20261215T100000Z")), json!("confidential"));
}

#[test]
fn an_all_class_edit_compares_written_override_values() {
    let mut f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
               BEGIN:VEVENT\r\nUID:team@tca\r\nDTSTAMP:20261201T000000Z\r\n\
               DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
               RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Team\r\nCLASS:X-TEAM\r\n\
               END:VEVENT\r\n\
               BEGIN:VEVENT\r\nUID:team@tca\r\nDTSTAMP:20261201T000000Z\r\n\
               RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\n\
               DTEND:20261222T110000Z\r\nSUMMARY:Team\r\nCLASS:CONFIDENTIAL\r\n\
               END:VEVENT\r\n\
               BEGIN:VEVENT\r\nUID:team@tca\r\nDTSTAMP:20261201T000000Z\r\n\
               RECURRENCE-ID:20261229T100000Z\r\nDTSTART:20261229T100000Z\r\n\
               DTEND:20261229T110000Z\r\nSUMMARY:Team\r\nclass:x-team\r\n\
               END:VEVENT\r\n\
               END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/team.ics",
            None,
            raw.as_bytes(),
        )
        .unwrap();
    contract::update_event(
        &mut f.store,
        &id(f.cal, "team@tca", None),
        &EventFields {
            class: Some(EventClass::Public),
            transparency: None,
            ..EventFields::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    let class_of = |recurrence_id: Option<&str>| {
        json_of(
            contract::get_occurrence(&f.store, &id(f.cal, "team@tca", recurrence_id), "UTC")
                .unwrap(),
        )["occurrence"]["class"]
            .clone()
    };
    // The Override written with the Primary's old value (case aside) follows.
    assert_eq!(class_of(Some("20261229T100000Z")), json!("public"));
    // One with a different written value keeps it, even though both parse to
    // the same display fallback.
    assert_eq!(class_of(Some("20261222T100000Z")), json!("confidential"));
    assert_eq!(class_of(Some("20261215T100000Z")), json!("public"));
}

#[test]
fn update_event_round_trips_the_class_at_every_scope() {
    let mut f = fixture();
    let read = |f: &Fixture, uid: &str, recurrence: Option<&str>| {
        let occurrence = id(f.cal, uid, recurrence);
        let detail = contract::get_occurrence(&f.store, &occurrence, "UTC")
            .unwrap_or_else(|err| panic!("{recurrence:?}: {err:?}"));
        json_of(detail)["occurrence"]["class"].clone()
    };
    let edit = |f: &mut Fixture, uid: &str, recurrence: Option<&str>, scope: Scope, class| {
        contract::update_event(
            &mut f.store,
            &id(f.cal, uid, recurrence),
            &EventFields {
                class: Some(class),
                transparency: None,
                ..EventFields::default()
            },
            scope,
            "UTC",
        )
    };
    let standup = "standup@tca";
    assert_eq!(read(&f, standup, None), json!("public"));
    edit(&mut f, standup, None, Scope::All, EventClass::Private).unwrap();
    assert_eq!(read(&f, standup, None), json!("private"));
    // Clearing writes PUBLIC explicitly.
    edit(&mut f, standup, None, Scope::All, EventClass::Public).unwrap();
    assert_eq!(read(&f, standup, None), json!("public"));

    let weekly = "weekly@tca";
    let overridden = Some("20261222T100000Z");
    // A class-only edit is a normal field edit: accepted, not "nothing".
    edit(
        &mut f,
        weekly,
        overridden,
        Scope::ThisOne,
        EventClass::Private,
    )
    .unwrap();
    assert_eq!(read(&f, weekly, overridden), json!("private"));
    assert_eq!(read(&f, weekly, Some("20261215T100000Z")), json!("public"));
    // The Series turns confidential; the Override that wrote PRIVATE keeps it.
    edit(&mut f, weekly, None, Scope::All, EventClass::Confidential).unwrap();
    assert_eq!(read(&f, weekly, overridden), json!("private"));
    assert_eq!(
        read(&f, weekly, Some("20261215T100000Z")),
        json!("confidential")
    );
    // An Override that mirrors the Series follows it, and clearing back to
    // public on one Occurrence stops its inheritance.
    edit(
        &mut f,
        weekly,
        overridden,
        Scope::ThisOne,
        EventClass::Public,
    )
    .unwrap();
    assert_eq!(read(&f, weekly, overridden), json!("public"));
    edit(&mut f, weekly, None, Scope::All, EventClass::Private).unwrap();
    assert_eq!(read(&f, weekly, overridden), json!("public"));
    assert_eq!(read(&f, weekly, Some("20261215T100000Z")), json!("private"));

    // This and following: the Split tail's Primary carries the new class.
    edit(
        &mut f,
        weekly,
        Some("20261229T100000Z"),
        Scope::ThisAndFollowing,
        EventClass::Confidential,
    )
    .unwrap();
    let range = json_of(
        contract::get_calendar_range(
            &f.store,
            &CalendarRangeQuery {
                from_date: "2026-12-14".into(),
                to_date: "2027-01-10".into(),
                calendar_ids: vec![f.cal.raw()],
                display_zone: "UTC".into(),
            },
        )
        .unwrap(),
    );
    let class_at = |instant: &str| {
        range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|one| one["start"]["instantUtc"] == json!(instant))
            .unwrap_or_else(|| panic!("{instant} in {range}"))["class"]
            .clone()
    };
    assert_eq!(class_at("2026-12-15T10:00:00Z"), json!("private"));
    assert_eq!(class_at("2026-12-22T11:00:00Z"), json!("public"));
    assert_eq!(class_at("2027-01-05T10:00:00Z"), json!("confidential"));

    let err = contract::update_event(
        &mut f.store,
        &id(f.cal, weekly, None),
        &EventFields::default(),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.message, "the edit changes nothing");
}

#[test]
fn create_event_writes_a_given_class_and_none_by_default() {
    let mut f = fixture();
    let base = NewEvent {
        categories: None,
        class: None,
        transparency: None,
        calendar_id: f.cal.raw(),
        title: "Plain".into(),
        location: None,
        description: None,
        all_day: false,
        start: "2026-12-18T13:00".into(),
        end: "2026-12-18T14:00".into(),
        reminders: None,
        recurrence: None,
        attendees: vec![],
    };
    fn class_of(f: &Fixture, id: &OccurrenceId) -> Value {
        json_of(contract::get_occurrence(&f.store, id, "UTC").unwrap())["occurrence"]["class"]
            .clone()
    }
    let created = contract::create_event(&mut f.store, &base, "UTC").unwrap();
    assert_eq!(class_of(&f, &created.upserted[0].id), json!("public"));

    let private = NewEvent {
        title: "Secret".into(),
        class: Some(EventClass::Private),
        transparency: None,
        ..base.clone()
    };
    let created = contract::create_event(&mut f.store, &private, "UTC").unwrap();
    assert_eq!(class_of(&f, &created.upserted[0].id), json!("private"));

    // The All-day branch carries it too.
    let all_day = NewEvent {
        title: "Trip".into(),
        class: Some(EventClass::Confidential),
        transparency: None,
        all_day: true,
        start: "2026-12-20".into(),
        end: "2026-12-21".into(),
        ..base
    };
    let created = contract::create_event(&mut f.store, &all_day, "UTC").unwrap();
    assert_eq!(class_of(&f, &created.upserted[0].id), json!("confidential"));
}

#[test]
fn occurrence_transparency_reads_free_only_for_transparent() {
    let f = fixture();
    let event = |uid: &str, extra: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:{uid}@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:{uid}\r\n\
             {extra}END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    };
    for (name, extra) in [
        ("plain", ""),
        ("opaque", "TRANSP:OPAQUE\r\n"),
        ("free", "TRANSP:TRANSPARENT\r\n"),
        ("lower", "transp:transparent\r\n"),
        ("unknown", "TRANSP:TENTATIVE\r\n"),
    ] {
        f.store
            .record_server_copy(
                f.cal,
                &format!("/dav/calendars/me/work/{name}.ics"),
                None,
                event(name, extra).as_bytes(),
            )
            .unwrap();
    }
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let transparency_of = |uid: &str| {
        range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|one| one["id"]["uid"] == json!(format!("{uid}@tca")))
            .unwrap_or_else(|| panic!("{uid} in {range}"))["transparency"]
            .clone()
    };
    // Only TRANSPARENT is free; absent, explicit OPAQUE and an unknown
    // value all mean busy, the standard's default.
    assert_eq!(transparency_of("plain"), json!("busy"));
    assert_eq!(transparency_of("opaque"), json!("busy"));
    assert_eq!(transparency_of("free"), json!("free"));
    assert_eq!(transparency_of("lower"), json!("free"));
    assert_eq!(transparency_of("unknown"), json!("busy"));
}

#[test]
fn an_occurrence_inherits_the_series_transparency_unless_its_override_writes_one() {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
               BEGIN:VEVENT\r\nUID:lunch@tca\r\nDTSTAMP:20261201T000000Z\r\n\
               DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
               RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Lunch\r\nTRANSP:TRANSPARENT\r\n\
               END:VEVENT\r\n\
               BEGIN:VEVENT\r\nUID:lunch@tca\r\nDTSTAMP:20261201T000000Z\r\n\
               RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\n\
               DTEND:20261222T110000Z\r\nSUMMARY:Lunch\r\nTRANSP:OPAQUE\r\n\
               END:VEVENT\r\n\
               END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/lunch.ics",
            None,
            raw.as_bytes(),
        )
        .unwrap();
    let transparency_of = |recurrence_id: Option<&str>| {
        let detail = json_of(
            contract::get_occurrence(&f.store, &id(f.cal, "lunch@tca", recurrence_id), "UTC")
                .unwrap(),
        );
        detail["occurrence"]["transparency"].clone()
    };
    // The Override writes OPAQUE, so it is busy; its sibling inherits free.
    assert_eq!(transparency_of(Some("20261222T100000Z")), json!("busy"));
    assert_eq!(transparency_of(Some("20261215T100000Z")), json!("free"));
}

#[test]
fn update_event_round_trips_transparency_at_every_scope() {
    let mut f = fixture();
    let read = |f: &Fixture, uid: &str, recurrence: Option<&str>| {
        let occurrence = id(f.cal, uid, recurrence);
        let detail = contract::get_occurrence(&f.store, &occurrence, "UTC")
            .unwrap_or_else(|err| panic!("{recurrence:?}: {err:?}"));
        json_of(detail)["occurrence"]["transparency"].clone()
    };
    let edit = |f: &mut Fixture, uid: &str, recurrence: Option<&str>, scope, transparency| {
        contract::update_event(
            &mut f.store,
            &id(f.cal, uid, recurrence),
            &EventFields {
                transparency: Some(transparency),
                ..EventFields::default()
            },
            scope,
            "UTC",
        )
    };
    let standup = "standup@tca";
    assert_eq!(read(&f, standup, None), json!("busy"));
    edit(&mut f, standup, None, Scope::All, EventTransparency::Free).unwrap();
    assert_eq!(read(&f, standup, None), json!("free"));
    // Back to busy is written explicitly, so it never falls back to a free
    // Series.
    edit(&mut f, standup, None, Scope::All, EventTransparency::Busy).unwrap();
    assert_eq!(read(&f, standup, None), json!("busy"));

    let weekly = "weekly@tca";
    let overridden = Some("20261222T100000Z");
    edit(
        &mut f,
        weekly,
        overridden,
        Scope::ThisOne,
        EventTransparency::Free,
    )
    .unwrap();
    assert_eq!(read(&f, weekly, overridden), json!("free"));
    assert_eq!(read(&f, weekly, Some("20261215T100000Z")), json!("busy"));
    // The Override keeps its own choice when the Series changes.
    edit(&mut f, weekly, None, Scope::All, EventTransparency::Free).unwrap();
    assert_eq!(read(&f, weekly, overridden), json!("free"));
    assert_eq!(read(&f, weekly, Some("20261215T100000Z")), json!("free"));
    edit(
        &mut f,
        weekly,
        overridden,
        Scope::ThisOne,
        EventTransparency::Busy,
    )
    .unwrap();
    assert_eq!(read(&f, weekly, overridden), json!("busy"));
    assert_eq!(read(&f, weekly, Some("20261215T100000Z")), json!("free"));
}

#[test]
fn create_event_writes_free_only_when_asked() {
    let mut f = fixture();
    let base = NewEvent {
        categories: None,
        class: None,
        transparency: None,
        calendar_id: f.cal.raw(),
        title: "Plain".into(),
        location: None,
        description: None,
        all_day: false,
        start: "2026-12-18T13:00".into(),
        end: "2026-12-18T14:00".into(),
        reminders: None,
        recurrence: None,
        attendees: vec![],
    };
    let written = |f: &Fixture, uid: &str| {
        String::from_utf8(
            f.store
                .local_event(f.cal, uid)
                .unwrap()
                .unwrap()
                .event
                .to_bytes(),
        )
        .unwrap()
    };
    let created = contract::create_event(&mut f.store, &base, "UTC").unwrap();
    let uid = created.upserted[0].id.uid.clone();
    assert_eq!(created.upserted[0].transparency, EventTransparency::Busy);
    // Busy is the default, and written without a TRANSP line.
    assert!(
        !written(&f, &uid).contains("TRANSP"),
        "{}",
        written(&f, &uid)
    );

    let free = NewEvent {
        title: "Lunch".into(),
        transparency: Some(EventTransparency::Free),
        ..base.clone()
    };
    let created = contract::create_event(&mut f.store, &free, "UTC").unwrap();
    let uid = created.upserted[0].id.uid.clone();
    assert_eq!(created.upserted[0].transparency, EventTransparency::Free);
    assert!(written(&f, &uid).contains("TRANSP:TRANSPARENT"));

    // The All-day branch carries it too.
    let all_day = NewEvent {
        title: "Trip".into(),
        transparency: Some(EventTransparency::Free),
        all_day: true,
        start: "2026-12-20".into(),
        end: "2026-12-21".into(),
        ..base
    };
    let created = contract::create_event(&mut f.store, &all_day, "UTC").unwrap();
    assert_eq!(created.upserted[0].transparency, EventTransparency::Free);
}

#[test]
fn categories_are_trimmed_deduplicated_and_refused_with_control_characters() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    contract::update_event(
        &mut f.store,
        &standup,
        &EventFields {
            categories: Some(vec![
                "  Work ".into(),
                String::new(),
                "work".into(),
                "Private".into(),
            ]),
            ..EventFields::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    let detail = json_of(contract::get_occurrence(&f.store, &standup, "UTC").unwrap());
    assert_eq!(
        detail["occurrence"]["categories"],
        json!(["Work", "Private"])
    );

    let err = contract::update_event(
        &mut f.store,
        &standup,
        &EventFields {
            categories: Some(vec!["bad\nline".into()]),
            ..EventFields::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn category_colours_set_collapse_case_and_clear() {
    let f = fixture();
    assert_eq!(contract::get_category_colors(&f.store).unwrap(), vec![]);
    contract::set_category_color(&f.store, "Work", Some("#6E56CF".into())).unwrap();
    // The key is case-insensitive: the first spelling stays, the colour changes.
    contract::set_category_color(&f.store, "work", Some("#0b8fd6".into())).unwrap();
    let colors = contract::get_category_colors(&f.store).unwrap();
    assert_eq!(colors.len(), 1);
    assert_eq!(colors[0].name, "Work");
    assert_eq!(colors[0].color, "#0b8fd6");
    // A custom colour is accepted too, normalized to lowercase.
    contract::set_category_color(&f.store, "Work", Some("#A1B2C3".into())).unwrap();
    let colors = contract::get_category_colors(&f.store).unwrap();
    assert_eq!(colors[0].color, "#a1b2c3");
    // Anything but one opaque #rrggbb hex value is refused, as for Calendars.
    for bad in INVALID_COLORS {
        assert_eq!(
            contract::set_category_color(&f.store, "Work", Some(bad.into()))
                .unwrap_err()
                .kind,
            ErrorKind::Validation,
            "{bad:?} was accepted"
        );
    }
    contract::set_category_color(&f.store, "Work", None).unwrap();
    assert_eq!(contract::get_category_colors(&f.store).unwrap(), vec![]);

    // SQLite's NOCASE folds ASCII only; the store still treats non-ASCII
    // spellings as one Category and keeps the first spelling.
    contract::set_category_color(&f.store, "École", Some("#6e56cf".into())).unwrap();
    contract::set_category_color(&f.store, "école", Some("#0b8fd6".into())).unwrap();
    let colors = contract::get_category_colors(&f.store).unwrap();
    assert_eq!(colors.len(), 1);
    assert_eq!(colors[0].name, "École");
    assert_eq!(colors[0].color, "#0b8fd6");
    contract::set_category_color(&f.store, "ÉCOLE", None).unwrap();
    assert_eq!(contract::get_category_colors(&f.store).unwrap(), vec![]);
}

#[test]
fn update_event_refuses_moves_it_cannot_make_yet() {
    let mut f = fixture();
    let times = Some(("2026-12-15T10:00", "2026-12-15T11:00"));
    // All-day times come with #38.
    let allday = id(f.cal, "allday@tca", None);
    let err = contract::update_event(
        &mut f.store,
        &allday,
        &fields(None, None, times),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    let standup = id(f.cal, "standup@tca", None);
    let backwards = Some(("2026-12-15T11:00", "2026-12-15T10:00"));
    let err = contract::update_event(
        &mut f.store,
        &standup,
        &fields(None, None, backwards),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

const FLOATING: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:floating@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261217T090000\r\n\
DTEND:20261217T100000\r\n\
SUMMARY:Gym\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

#[test]
fn moving_a_floating_event_keeps_the_wall_clock_it_was_told() {
    let mut f = fixture();
    let href = "/dav/calendars/me/work/floating.ics";
    f.store
        .record_server_copy(f.cal, href, Some("\"1\""), FLOATING.as_bytes())
        .unwrap();
    let gym = id(f.cal, "floating@tca", None);
    let times = Some(("2026-12-17T10:00", "2026-12-17T11:30"));
    let result = json_of(
        contract::update_event(
            &mut f.store,
            &gym,
            &fields(None, None, times),
            Scope::All,
            "Europe/Berlin",
        )
        .unwrap(),
    );
    // Floating time belongs to no zone: told 10:00, it reads 10:00 on
    // any clock.
    let moved = &result["upserted"][0];
    assert_eq!(moved["start"]["local"], "2026-12-17T10:00:00");
    assert_eq!(moved["start"]["zoneId"], Value::Null);
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "America/New_York")).unwrap());
    let gym = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["title"] == "Gym")
        .unwrap();
    assert_eq!(gym["start"]["local"], "2026-12-17T10:00:00");
    assert_eq!(gym["end"]["local"], "2026-12-17T11:30:00");
}

#[test]
fn an_update_that_changes_nothing_is_refused() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    let err = contract::update_event(
        &mut f.store,
        &standup,
        &fields(None, None, None),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

/// 02:30 CET on 2026-10-25 in Berlin: the second pass of the repeated
/// hour, written in UTC.
const SECOND_PASS: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:night@tca\r\n\
DTSTAMP:20261001T000000Z\r\n\
DTSTART:20261025T013000Z\r\n\
DTEND:20261025T023000Z\r\n\
SUMMARY:Night\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

#[test]
fn endpoint_objects_preserve_the_selected_repeated_hour_pass() {
    let mut f = fixture();
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/night.ics",
            Some("\"1\""),
            SECOND_PASS.as_bytes(),
        )
        .unwrap();
    let night = id(f.cal, "night@tca", None);
    let fields: EventFields = serde_json::from_value(json!({
        "start": {
            "local": "2026-10-25T02:30:00",
            "zoneId": "Europe/Berlin",
            "instantUtc": "2026-10-25T01:30:00Z"
        },
        "end": {
            "local": "2026-10-25T02:45:00",
            "zoneId": "Europe/Berlin",
            "instantUtc": "2026-10-25T01:45:00Z"
        }
    }))
    .unwrap();
    let result = json_of(
        contract::update_event(&mut f.store, &night, &fields, Scope::All, "Europe/Berlin").unwrap(),
    );
    assert_eq!(
        result["upserted"][0]["start"]["instantUtc"],
        "2026-10-25T01:30:00Z"
    );
    assert_eq!(
        result["upserted"][0]["end"]["instantUtc"],
        "2026-10-25T01:45:00Z"
    );
}

#[test]
fn resizing_only_the_end_keeps_a_start_in_the_repeated_hour() {
    let mut f = fixture();
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/night.ics",
            Some("\"1\""),
            SECOND_PASS.as_bytes(),
        )
        .unwrap();
    let night = id(f.cal, "night@tca", None);
    let times = Some(("2026-10-25T02:30", "2026-10-25T03:45"));
    let result = json_of(
        contract::update_event(
            &mut f.store,
            &night,
            &fields(None, None, times),
            Scope::All,
            "Europe/Berlin",
        )
        .unwrap(),
    );
    assert_eq!(
        result["upserted"][0]["start"]["instantUtc"],
        "2026-10-25T01:30:00Z"
    );
    assert_eq!(
        result["upserted"][0]["end"]["instantUtc"],
        "2026-10-25T02:45:00Z"
    );
}

#[test]
fn list_calendars_marks_a_read_only_calendar() {
    let f = fixture();
    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["readOnly"], false);

    f.store.set_calendar_read_only(f.cal, true).unwrap();
    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["readOnly"], true);
}

#[test]
fn every_occurrence_of_a_read_only_calendar_is_read_only_because_of_it() {
    let f = fixture();
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    let planning = &range["occurrences"][2];
    assert_eq!(planning["title"], "Planning");
    assert_eq!(planning["readOnly"], true, "an Invitation stays read-only");
    assert_eq!(
        planning["calendarReadOnly"], false,
        "but not because of its Calendar"
    );
    assert_eq!(range["occurrences"][0]["calendarReadOnly"], false);

    f.store.set_calendar_read_only(f.cal, true).unwrap();
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    for occurrence in range["occurrences"].as_array().unwrap() {
        assert_eq!(occurrence["readOnly"], true, "{occurrence}");
        assert_eq!(occurrence["calendarReadOnly"], true, "{occurrence}");
    }
    let detail = json_of(
        contract::get_occurrence(&f.store, &id(f.cal, "standup@tca", None), "Europe/Berlin")
            .unwrap(),
    );
    assert_eq!(detail["occurrence"]["readOnly"], true);
    assert_eq!(detail["occurrence"]["calendarReadOnly"], true);
}

#[test]
fn writes_to_a_read_only_calendar_are_refused_and_queue_nothing() {
    let mut f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    let before = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let standup = id(f.cal, "standup@tca", None);

    let created = contract::create_event(
        &mut f.store,
        &NewEvent {
            categories: None,
            class: None,
            transparency: None,
            calendar_id: f.cal.raw(),
            title: "Not sent".into(),
            location: None,
            description: None,
            all_day: false,
            start: "2026-12-14T09:00".into(),
            end: "2026-12-14T10:00".into(),
            reminders: None,
            recurrence: None,
            attendees: vec![],
        },
        "UTC",
    );
    let updated = contract::update_event(
        &mut f.store,
        &standup,
        &fields(Some("Daily"), None, None),
        Scope::All,
        "UTC",
    );
    let deleted = contract::delete_event(&mut f.store, &standup, Scope::All, "UTC");
    for err in [
        created.unwrap_err(),
        updated.unwrap_err(),
        deleted.unwrap_err(),
    ] {
        assert_eq!(err.kind, ErrorKind::ReadOnly);
        assert!(err.message.contains("read-only"), "{}", err.message);
    }

    assert!(contract::list_pending_changes(&f.store).unwrap().is_empty());
    let after = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    assert_eq!(before, after);
}

#[test]
fn changes_queued_before_a_calendar_turns_read_only_can_still_be_discarded() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    contract::update_event(
        &mut f.store,
        &standup,
        &fields(Some("Daily"), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let retitled = contract::list_pending_changes(&f.store).unwrap()[0].change_id;
    contract::delete_event(
        &mut f.store,
        &id(f.cal, "allday@tca", None),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let removed = contract::list_pending_changes(&f.store).unwrap()[1].change_id;
    f.store.set_calendar_read_only(f.cal, true).unwrap();

    contract::discard_pending_change(&mut f.store, retitled).unwrap();
    contract::discard_pending_change(&mut f.store, removed).unwrap();
    assert!(contract::list_pending_changes(&f.store).unwrap().is_empty());
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    assert!(titles(&range).contains(&"Standup"));
    assert!(titles(&range).contains(&"Offsite"));
}

fn weekly_titles(f: &Fixture, cal: CalendarId) -> Vec<(String, String)> {
    let query = CalendarRangeQuery {
        from_date: "2026-12-14".into(),
        to_date: "2027-01-10".into(),
        calendar_ids: vec![cal.raw()],
        display_zone: "UTC".into(),
    };
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|occurrence| {
            matches!(
                occurrence["title"].as_str(),
                Some("Weekly" | "Weekly (moved)" | "From here" | "Only this")
            )
        })
        .map(|occurrence| {
            (
                occurrence["id"]["recurrenceId"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
                occurrence["title"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect()
}

#[test]
fn this_one_edit_lands_on_an_override_only_for_that_occurrence() {
    let mut f = fixture();
    let occurrence = id(f.cal, "weekly@tca", Some("20261229T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &fields(Some("Only this"), None, None),
        Scope::ThisOne,
        "UTC",
    )
    .unwrap();
    let titles = weekly_titles(&f, f.cal);
    assert_eq!(
        titles,
        vec![
            ("20261215T100000Z".into(), "Weekly".into()),
            ("20261222T100000Z".into(), "Weekly (moved)".into()),
            ("20261229T100000Z".into(), "Only this".into()),
            ("20270105T100000Z".into(), "Weekly".into()),
        ]
    );
}

#[test]
fn this_one_delete_excludes_the_occurrence_and_drops_its_override() {
    let mut f = fixture();
    // The Dec 22 Occurrence carries an Override; excluding it drops both.
    let occurrence = id(f.cal, "weekly@tca", Some("20261222T100000Z"));
    contract::delete_event(&mut f.store, &occurrence, Scope::ThisOne, "UTC").unwrap();
    let detail = contract::get_occurrence(&f.store, &occurrence, "UTC").unwrap_err();
    assert_eq!(detail.kind, ErrorKind::NotFound);
    assert_eq!(weekly_titles(&f, f.cal).len(), 3);
}

#[test]
fn a_retained_override_is_edited_and_deleted_as_its_own_component() {
    let mut f = fixture();
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/retained.ics",
            Some("\"1\""),
            RETAINED.as_bytes(),
        )
        .unwrap();
    let read = |f: &Fixture, recurrence: Option<&str>| {
        json_of(
            contract::get_occurrence(&f.store, &id(f.cal, "retained@tca", recurrence), "UTC")
                .unwrap(),
        )["occurrence"]
            .clone()
    };
    let primary = read(&f, None);
    let one = read(&f, Some("20261222T100000Z"));
    assert_eq!(primary["title"], "Former series");
    assert_eq!(one["title"], "Retained override");
    // Both are single cards of a resource that no longer repeats.
    assert_eq!(primary["isSeries"], false);
    assert_eq!(one["isSeries"], false);
    assert_eq!(one["isOverride"], true);

    // The card's own edit (the UI sends "all" for a non-Series) writes
    // only its VEVENT.
    contract::update_event(
        &mut f.store,
        &id(f.cal, "retained@tca", Some("20261222T100000Z")),
        &fields(Some("Renamed"), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap();
    assert_eq!(read(&f, Some("20261222T100000Z"))["title"], "Renamed");
    assert_eq!(read(&f, None)["title"], "Former series");

    // And deleting it takes only that component, never the former Primary.
    contract::delete_event(
        &mut f.store,
        &id(f.cal, "retained@tca", Some("20261222T100000Z")),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let gone = contract::get_occurrence(
        &f.store,
        &id(f.cal, "retained@tca", Some("20261222T100000Z")),
        "UTC",
    );
    assert_eq!(gone.unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(read(&f, None)["title"], "Former series");
}

#[test]
fn this_and_following_edit_splits_the_series_at_the_occurrence() {
    let mut f = fixture();
    let occurrence = id(f.cal, "weekly@tca", Some("20261229T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &fields(Some("From here"), None, None),
        Scope::ThisAndFollowing,
        "UTC",
    )
    .unwrap();
    let mut titles = weekly_titles(&f, f.cal);
    titles.sort();
    assert_eq!(
        titles,
        vec![
            ("20261215T100000Z".into(), "Weekly".into()),
            ("20261222T100000Z".into(), "Weekly (moved)".into()),
            ("20261229T100000Z".into(), "From here".into()),
            ("20270105T100000Z".into(), "From here".into()),
        ]
    );
}

#[test]
fn this_and_following_delete_ends_the_series_before_the_occurrence() {
    let mut f = fixture();
    let occurrence = id(f.cal, "weekly@tca", Some("20261229T100000Z"));
    contract::delete_event(&mut f.store, &occurrence, Scope::ThisAndFollowing, "UTC").unwrap();
    assert_eq!(
        weekly_titles(&f, f.cal),
        vec![
            ("20261215T100000Z".into(), "Weekly".into()),
            ("20261222T100000Z".into(), "Weekly (moved)".into()),
        ]
    );
}

#[test]
fn moving_to_another_calendar_shows_the_event_and_can_be_discarded() {
    let mut f = fixture();
    let other = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/other/", "Other")
        .unwrap();
    let standup = id(f.cal, "standup@tca", None);
    let mut move_fields = fields(None, None, None);
    move_fields.calendar_id = Some(other.raw());
    contract::update_event(
        &mut f.store,
        &standup,
        &move_fields,
        Scope::All,
        "Europe/Berlin",
    )
    .unwrap();
    let pending = f.store.pending_changes().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, "move");
    let in_other =
        json_of(contract::get_calendar_range(&f.store, &week(other, "Europe/Berlin")).unwrap());
    assert!(
        in_other["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .any(|occurrence| occurrence["title"] == "Standup")
    );
    let change = contract::list_pending_changes(&f.store).unwrap()[0].change_id;
    contract::discard_pending_change(&mut f.store, change).unwrap();
    let in_source =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    assert!(
        in_source["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .any(|occurrence| occurrence["title"] == "Standup")
    );
    let in_other =
        json_of(contract::get_calendar_range(&f.store, &week(other, "Europe/Berlin")).unwrap());
    assert!(
        in_other["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .all(|occurrence| occurrence["title"] != "Standup")
    );
}

#[test]
fn moving_a_two_day_all_day_event_back_and_forth_is_not_refused() {
    let mut f = fixture();
    let other = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/other/", "Other")
        .unwrap();
    let href = "/dav/calendars/me/work/offsite.ics";
    let raw = "BEGIN:VCALENDAR\r\n\
        VERSION:2.0\r\n\
        PRODID:-//tca//tests//EN\r\n\
        BEGIN:VEVENT\r\n\
        UID:offsite@tca\r\n\
        DTSTAMP:20261201T000000Z\r\n\
        DTSTART;VALUE=DATE:20261217\r\n\
        DTEND;VALUE=DATE:20261219\r\n\
        SUMMARY:Two-day offsite\r\n\
        END:VEVENT\r\n\
        END:VCALENDAR\r\n";
    f.store
        .record_server_copy(f.cal, href, Some("\"9\""), raw.as_bytes())
        .unwrap();

    let offsite = id(f.cal, "offsite@tca", None);
    let mut to_other = fields(None, None, None);
    to_other.calendar_id = Some(other.raw());
    contract::update_event(
        &mut f.store,
        &offsite,
        &to_other,
        Scope::All,
        "Europe/Berlin",
    )
    .unwrap();

    // Back again before the first move settled: its source row is still
    // a tombstone holding the old href, so the second move takes a fresh
    // name instead of being refused.
    let moved = id(other, "offsite@tca", None);
    let mut back = fields(None, None, None);
    back.calendar_id = Some(f.cal.raw());
    contract::update_event(&mut f.store, &moved, &back, Scope::All, "Europe/Berlin").unwrap();

    assert_eq!(f.store.pending_changes().unwrap().len(), 2);
    let back_home = f
        .store
        .local_event(f.cal, "offsite@tca")
        .unwrap()
        .expect("the Event is back in its Calendar");
    assert_eq!(back_home.href, "/dav/calendars/me/work/offsite-2.ics");
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    assert!(
        range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .any(|occurrence| occurrence["title"] == "Two-day offsite")
    );
}

#[test]
fn moving_to_another_calendar_is_refused_across_accounts_and_scopes() {
    let mut f = fixture();
    let foreign_account = f
        .store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "other@example.org".into(),
            email_address: "Foreign".into(),
        })
        .unwrap();
    let foreign = f
        .store
        .add_calendar(foreign_account, "/dav/calendars/other/family/", "Family")
        .unwrap();
    let standup = id(f.cal, "standup@tca", None);
    let mut move_fields = fields(None, None, None);
    move_fields.calendar_id = Some(foreign.raw());
    let err = contract::update_event(&mut f.store, &standup, &move_fields, Scope::All, "UTC")
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    // A Series Occurrence can only move calendars whole: even to a
    // writable Calendar of the same Account, a scoped move is refused
    // and nothing is queued.
    let weekly = id(f.cal, "weekly@tca", Some("20261229T100000Z"));
    let other = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/other9/", "Other9")
        .unwrap();
    let mut move_fields = fields(None, None, None);
    move_fields.calendar_id = Some(other.raw());
    let same = contract::update_event(&mut f.store, &weekly, &move_fields, Scope::ThisOne, "UTC");
    assert_eq!(same.unwrap_err().kind, ErrorKind::Validation);
    assert!(
        f.store
            .pending_changes()
            .unwrap()
            .iter()
            .all(|change| change.kind != "move")
    );
}

#[test]
fn moving_a_not_yet_synced_event_can_be_discarded() {
    let mut f = fixture();
    let other = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/other2/", "Other2")
        .unwrap();
    let created = contract::create_event(
        &mut f.store,
        &NewEvent {
            categories: None,
            class: None,
            transparency: None,
            calendar_id: f.cal.raw(),
            title: "Draft".into(),
            location: None,
            description: None,
            all_day: false,
            start: "2026-12-17T13:00".into(),
            end: "2026-12-17T14:00".into(),
            reminders: None,
            recurrence: None,
            attendees: vec![],
        },
        "UTC",
    )
    .unwrap();
    let uid = created.upserted[0].id.uid.clone();
    let draft = id(f.cal, &uid, None);
    let mut move_fields = fields(None, None, None);
    move_fields.calendar_id = Some(other.raw());
    contract::update_event(&mut f.store, &draft, &move_fields, Scope::All, "UTC").unwrap();
    assert!(f.store.local_event(other, &uid).unwrap().is_some());
    assert!(f.store.local_event(f.cal, &uid).unwrap().is_none());
    let pending = f.store.pending_changes().unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].kind, "move");

    let move_change = pending[0].id;
    contract::discard_pending_change(&mut f.store, move_change.raw()).unwrap();
    // Discarding the move restores the local Create it was based on.
    assert!(f.store.local_event(f.cal, &uid).unwrap().is_some());
    assert!(f.store.local_event(other, &uid).unwrap().is_none());
    assert_eq!(f.store.pending_changes().unwrap().len(), 1);
    assert_eq!(f.store.pending_changes().unwrap()[0].kind, "create");
}

/// The Split still creates the new Series, so discarding its Move must not
/// queue a second Create for it.
#[test]
fn discarding_the_move_of_an_unsynced_split_leaves_the_split_to_create_it() {
    let mut f = fixture();
    let other = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/other3/", "Other3")
        .unwrap();
    let split = contract::update_event(
        &mut f.store,
        &id(f.cal, "weekly@tca", Some("20261222T100000Z")),
        &fields(Some("Later"), None, None),
        Scope::ThisAndFollowing,
        "UTC",
    )
    .unwrap();
    let uid = split
        .upserted
        .iter()
        .find(|occurrence| occurrence.title == "Later")
        .unwrap()
        .id
        .uid
        .clone();
    let kinds = |f: &Fixture| -> Vec<String> {
        let changes = f.store.pending_changes().unwrap();
        changes.into_iter().map(|change| change.kind).collect()
    };
    assert_eq!(kinds(&f), ["split"]);
    let to_other = EventFields {
        calendar_id: Some(other.raw()),
        ..fields(None, None, None)
    };
    contract::update_event(
        &mut f.store,
        &id(f.cal, &uid, None),
        &to_other,
        Scope::All,
        "UTC",
    )
    .unwrap();
    assert_eq!(kinds(&f), ["split", "move"]);

    let moved = f.store.pending_changes().unwrap()[1].id;
    contract::discard_pending_change(&mut f.store, moved.raw()).unwrap();
    assert_eq!(kinds(&f), ["split"]);
    assert!(f.store.local_event(f.cal, &uid).unwrap().is_some());
    assert!(f.store.local_event(other, &uid).unwrap().is_none());
}

#[test]
fn an_all_drag_of_a_shorter_override_keeps_the_primary_duration() {
    let mut f = fixture();
    // Weekly's Primary is 10:00-11:00; its Dec 29 occurrence has no
    // Override in the fixture, so first make one shorter via ThisOne,
    // then drag it (All) an hour later keeping its 30 minutes.
    let occurrence = id(f.cal, "weekly@tca", Some("20261229T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &fields(None, None, Some(("2026-12-29T10:00", "2026-12-29T10:30"))),
        Scope::ThisOne,
        "UTC",
    )
    .unwrap();
    contract::update_event(
        &mut f.store,
        &occurrence,
        &fields(None, None, Some(("2026-12-29T11:00", "2026-12-29T11:30"))),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let mut query = week(f.cal, "UTC");
    query.from_date = "2026-12-14".into();
    query.to_date = "2027-01-10".into();
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    let weekly: Vec<&serde_json::Value> = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| {
            o["id"]["uid"]
                .as_str()
                .is_some_and(|u| u.starts_with("weekly"))
        })
        .collect();
    // Ordinary occurrences keep the Primary's hour, now 11:00-12:00;
    // the formerly-shorter Override keeps its own 30 minutes at its
    // shifted identity (11:00-11:30 on Dec 29).
    let spans: Vec<(String, String)> = weekly
        .iter()
        .filter_map(|o| {
            Some((
                o["start"]["local"].as_str()?.to_owned(),
                o["end"]["local"].as_str()?.to_owned(),
            ))
        })
        .collect();
    assert!(
        spans.contains(&("2026-12-15T11:00:00".into(), "2026-12-15T12:00:00".into())),
        "{spans:?}"
    );
    assert!(
        spans.contains(&("2026-12-29T11:00:00".into(), "2026-12-29T11:30:00".into())),
        "{spans:?}"
    );
}

#[test]
fn discarding_a_move_whose_destination_feeds_a_later_move_is_refused_until_reversed() {
    let mut f = fixture();
    let b = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/chain-b/", "ChainB")
        .unwrap();
    let c = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/chain-c/", "ChainC")
        .unwrap();
    let standup = id(f.cal, "standup@tca", None);
    let mut to_b = fields(None, None, None);
    to_b.calendar_id = Some(b.raw());
    contract::update_event(&mut f.store, &standup, &to_b, Scope::All, "UTC").unwrap();
    let first = contract::list_pending_changes(&f.store).unwrap()[0].change_id;
    let in_b = id(b, "standup@tca", None);
    let mut to_c = fields(None, None, None);
    to_c.calendar_id = Some(c.raw());
    contract::update_event(&mut f.store, &in_b, &to_c, Scope::All, "UTC").unwrap();
    let second = contract::list_pending_changes(&f.store).unwrap()[1].change_id;

    // A->B cannot be discarded while B->C stands on it.
    let err = contract::discard_pending_change(&mut f.store, first).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    // Reverse order works: discard B->C, then A->B restores the source.
    contract::discard_pending_change(&mut f.store, second).unwrap();
    // The first Move still brings the Event to B: no Create beside it.
    let left = contract::list_pending_changes(&f.store).unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0].change_id, first);
    contract::discard_pending_change(&mut f.store, first).unwrap();
    assert!(f.store.local_event(f.cal, "standup@tca").unwrap().is_some());
    assert!(f.store.local_event(b, "standup@tca").unwrap().is_none());
    assert!(f.store.local_event(c, "standup@tca").unwrap().is_none());
}

#[test]
fn an_invitation_i_declined_is_marked_declined_in_the_range() {
    let f = fixture();
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    assert!(
        range["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .all(|occurrence| occurrence["declined"] == false)
    );

    let declined = INVITE.replace(
        "ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:",
        "ATTENDEE;CN=Me;PARTSTAT=DECLINED:",
    );
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), declined.as_bytes())
        .unwrap();
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let planning = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|occurrence| occurrence["title"] == "Planning")
        .unwrap();
    assert_eq!(planning["declined"], true);
}

#[test]
fn an_occurrence_i_declined_alone_is_marked_declined_and_the_rest_not() {
    let f = fixture();
    let series = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:invite-series@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261216T150000Z\r\n\
DTEND:20261216T160000Z\r\n\
RRULE:FREQ=DAILY;COUNT=2\r\n\
SUMMARY:Review\r\n\
ORGANIZER;CN=Chair:mailto:chair@example.org\r\n\
ATTENDEE;CN=Me;PARTSTAT=ACCEPTED:mailto:me@example.org\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:invite-series@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261217T150000Z\r\n\
DTSTART:20261217T150000Z\r\n\
DTEND:20261217T160000Z\r\n\
SUMMARY:Review\r\n\
ORGANIZER;CN=Chair:mailto:chair@example.org\r\n\
ATTENDEE;CN=Me;PARTSTAT=DECLINED:mailto:me@example.org\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/review.ics",
            Some("\"1\""),
            series.as_bytes(),
        )
        .unwrap();
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let declined: Vec<_> = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|occurrence| occurrence["title"] == "Review")
        .map(|occurrence| occurrence["declined"].as_bool().unwrap())
        .collect();
    assert_eq!(declined, vec![false, true]);
}

fn switching(start: &str, end: &str, all_day: bool) -> EventFields {
    EventFields {
        all_day: Some(all_day),
        ..fields(None, None, Some((start, end)))
    }
}

#[test]
fn a_timed_event_switches_to_all_day() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    let result = json_of(
        contract::update_event(
            &mut f.store,
            &standup,
            &switching("2026-12-14", "2026-12-16", true),
            Scope::All,
            "Europe/Berlin",
        )
        .unwrap(),
    );
    assert_eq!(result["upserted"][0]["allDay"], true);
    assert_eq!(result["upserted"][0]["start"], "2026-12-14");
    assert_eq!(result["upserted"][0]["end"], "2026-12-16");
    let event = f.store.local_event(f.cal, "standup@tca").unwrap().unwrap();
    let raw = String::from_utf8(event.event.to_bytes()).unwrap();
    assert!(raw.contains("DTSTART;VALUE=DATE:20261214\r\n"), "{raw}");
    assert!(raw.contains("DTEND;VALUE=DATE:20261216\r\n"), "{raw}");
    assert!(!raw.contains("TZID=Europe/Berlin:"), "{raw}");
    assert!(raw.contains("SUMMARY:Standup\r\n"), "{raw}");
}

#[test]
fn an_all_day_event_switches_to_timed_on_the_display_zone() {
    let mut f = fixture();
    let offsite = id(f.cal, "allday@tca", None);
    let result = json_of(
        contract::update_event(
            &mut f.store,
            &offsite,
            &switching("2026-12-17T09:00", "2026-12-17T10:00", false),
            Scope::All,
            "Europe/Berlin",
        )
        .unwrap(),
    );
    let moved = &result["upserted"][0];
    assert_eq!(moved["allDay"], false);
    assert_eq!(moved["start"]["local"], "2026-12-17T09:00:00");
    assert_eq!(moved["start"]["zoneId"], "Europe/Berlin");
    assert_eq!(moved["end"]["instantUtc"], "2026-12-17T09:00:00Z");
    let event = f.store.local_event(f.cal, "allday@tca").unwrap().unwrap();
    let raw = String::from_utf8(event.event.to_bytes()).unwrap();
    assert!(
        raw.contains("DTSTART;TZID=Europe/Berlin:20261217T090000\r\n"),
        "{raw}"
    );
    assert!(
        raw.contains("DTEND;TZID=Europe/Berlin:20261217T100000\r\n"),
        "{raw}"
    );
    assert!(
        raw.contains("BEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\n"),
        "{raw}"
    );
    assert!(!raw.contains("VALUE=DATE"), "{raw}");
    let reread = tca_core::ical::EventResource::parse(raw.clone()).unwrap();
    assert_eq!(reread.to_bytes(), raw.as_bytes());
}

#[test]
fn a_switch_of_kind_needs_both_endpoints_and_a_single_event() {
    let mut f = fixture();
    let series = contract::update_event(
        &mut f.store,
        &id(f.cal, "weekly@tca", None),
        &switching("2026-12-15", "2026-12-16", true),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(series.kind, ErrorKind::Validation);
    let one_end = contract::update_event(
        &mut f.store,
        &id(f.cal, "standup@tca", None),
        &EventFields {
            all_day: Some(true),
            ..fields(None, None, None)
        },
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(one_end.kind, ErrorKind::Validation);
    // The same kind as now is no switch: an ordinary date edit.
    contract::update_event(
        &mut f.store,
        &id(f.cal, "allday@tca", None),
        &switching("2026-12-18", "2026-12-19", true),
        Scope::All,
        "UTC",
    )
    .unwrap();
}

// ── Repeat rules (#288) ──────────────────────────────────────────────────

fn repeat(
    freq: RecurrenceFrequency,
    interval: u32,
    weekdays: Option<Vec<u8>>,
    end: RecurrenceEnd,
) -> Recurrence {
    Recurrence {
        freq,
        interval,
        weekdays,
        end,
    }
}

fn repeat_fields(rule: Recurrence) -> EventFields {
    EventFields {
        recurrence: Some(RecurrenceChange::Set { rule }),
        ..fields(None, None, None)
    }
}

fn raw_of(f: &Fixture, uid: &str) -> String {
    String::from_utf8(
        f.store
            .local_event(f.cal, uid)
            .unwrap()
            .unwrap()
            .event
            .to_bytes(),
    )
    .unwrap()
}

/// A Tuesday weekly Series with a Sunday extra date and a moved Override.
fn mixed_series() -> Fixture {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:mixed@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=6\r\nRDATE:20261220T100000Z\r\nEXDATE:20261229T100000Z\r\n\
SUMMARY:Mixed\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:mixed@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T110000Z\r\n\
DTEND:20261222T120000Z\r\nSUMMARY:Mixed (moved)\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/mixed.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    f
}

#[test]
fn create_event_writes_the_simple_rule_and_its_occurrences_follow() {
    let mut f = fixture();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "Biweekly",
        "start": "2026-12-14T09:00",
        "end": "2026-12-14T10:00",
        "recurrence": {
            "freq": "weekly",
            "interval": 2,
            "weekdays": [1, 3],
            "end": { "kind": "count", "count": 5 }
        }
    }))
    .unwrap();
    let result = json_of(contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap());
    let uid = result["upserted"][0]["id"]["uid"].as_str().unwrap();
    let raw = raw_of(&f, uid);
    assert!(
        raw.contains("RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;COUNT=5\r\n"),
        "{raw}"
    );
    let query = CalendarRangeQuery {
        from_date: "2026-12-14".into(),
        to_date: "2027-01-31".into(),
        calendar_ids: vec![f.cal.raw()],
        display_zone: "Europe/Berlin".into(),
    };
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    let starts: Vec<&str> = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|occurrence| occurrence["title"] == "Biweekly")
        .map(|occurrence| occurrence["start"]["local"].as_str().unwrap())
        .collect();
    assert_eq!(
        starts,
        [
            "2026-12-14T09:00:00",
            "2026-12-16T09:00:00",
            "2026-12-28T09:00:00",
            "2026-12-30T09:00:00",
            "2027-01-11T09:00:00",
        ]
    );
}

/// Monday to Friday, every week.
fn workdays(end: RecurrenceEnd) -> Recurrence {
    repeat(
        RecurrenceFrequency::Weekly,
        1,
        Some(vec![1, 2, 3, 4, 5]),
        end,
    )
}

/// The days Events titled `title` start on, in a window, on `zone`'s clock.
fn days_of(f: &Fixture, title: &str, from: &str, to: &str, zone: &str) -> Vec<String> {
    let query = CalendarRangeQuery {
        from_date: from.into(),
        to_date: to.into(),
        calendar_ids: vec![f.cal.raw()],
        display_zone: zone.into(),
    };
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|occurrence| occurrence["title"] == title)
        .map(|occurrence| {
            let start = &occurrence["start"];
            let text = start["local"].as_str().or(start.as_str()).unwrap();
            text[..10].to_owned()
        })
        .collect()
}

/// An Event named `uid`, with `lines` for its times and rule.
fn store_event(f: &Fixture, uid: &str, lines: &str) {
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\nBEGIN:VEVENT\r\n\
UID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n{lines}SUMMARY:Workdays\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    f.store
        .record_server_copy(
            f.cal,
            &format!("/dav/calendars/me/work/{uid}.ics"),
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
}

/// 09:00 to 09:15 UTC on every workday from Monday 14 December 2026.
const WORKDAY_SERIES: &str = "DTSTART:20261214T090000Z\r\nDTEND:20261214T091500Z\r\n\
RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR\r\n";

fn assert_weekend_refusal(err: &ApiError) {
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(
        (err.message.as_str(), err.field),
        (
            "A repeat on every workday has to start on a workday: pick a day from Monday to Friday.",
            Some(ErrorField::Weekdays)
        )
    );
}

#[test]
fn every_workday_skips_weekends_and_counts_workdays_only() {
    for times in [
        json!({"start": "2026-12-14T09:00", "end": "2026-12-14T09:15"}),
        json!({"allDay": true, "start": "2026-12-14", "end": "2026-12-15"}),
    ] {
        let mut f = fixture();
        let mut new = times.clone();
        new["recurrence"] = json!(workdays(RecurrenceEnd::Count { count: 10 }));
        new["reminders"] = json!([10]);
        create_from(&mut f, new).unwrap();
        let days = [
            "2026-12-14",
            "2026-12-15",
            "2026-12-16",
            "2026-12-17",
            "2026-12-18",
            "2026-12-21",
            "2026-12-22",
            "2026-12-23",
            "2026-12-24",
            "2026-12-25",
        ];
        assert_eq!(
            days_of(&f, "New", "2026-12-14", "2027-01-17", "Europe/Berlin"),
            days,
            "{times}"
        );
        // Day by day, each pass ending while that morning's Event is still on:
        // an Event that is over by then reminds of nothing.
        let mut at = Vec::new();
        let mut day: jiff::civil::Date = "2026-12-13".parse().unwrap();
        while day < "2027-01-17".parse().unwrap() {
            let next = day.tomorrow().unwrap();
            let due = contract::get_due_reminders(
                &f.store,
                &format!("{day}T08:00:00Z"),
                &format!("{next}T08:00:00Z"),
                "Europe/Berlin",
            )
            .unwrap();
            at.extend(
                due.into_iter()
                    .filter(|one| one.title == "New")
                    .map(|one| one.trigger_at),
            );
            day = next;
        }
        // 08:50 in Berlin on the day, or 23:50 the evening before an All-day.
        let expected: Vec<String> = days
            .iter()
            .map(|day| {
                let day: jiff::civil::Date = day.parse().unwrap();
                if times["allDay"] == true {
                    format!("{}T22:50:00Z", day.yesterday().unwrap())
                } else {
                    format!("{day}T07:50:00Z")
                }
            })
            .collect();
        assert_eq!(at, expected, "{times}");
    }
}

#[test]
fn every_workday_is_refused_on_a_new_event_starting_on_a_weekend() {
    let mut f = fixture();
    let rule = json!(workdays(RecurrenceEnd::Never));
    for (start, end, all_day) in [
        ("2026-12-19", "2026-12-20", true),
        ("2026-12-20", "2026-12-21", true),
        ("2026-12-19T09:00", "2026-12-19T09:15", false),
        // Still Friday in UTC, but Saturday on the Event's own clock.
        ("2026-12-19T00:30", "2026-12-19T01:00", false),
    ] {
        let event = json!({"allDay": all_day, "start": start, "end": end, "recurrence": rule});
        assert_weekend_refusal(&create_from(&mut f, event).unwrap_err());
    }
    assert!(f.store.pending_changes().unwrap().is_empty());

    // Any other weekly rule may start on a day it doesn't name.
    for (interval, weekdays) in [(2, vec![1, 2, 3, 4, 5]), (1, vec![1, 2, 3, 4])] {
        let rule = repeat(
            RecurrenceFrequency::Weekly,
            interval,
            Some(weekdays),
            RecurrenceEnd::Never,
        );
        create_from(
            &mut f,
            json!({"allDay": true, "start": "2026-12-19", "end": "2026-12-20", "recurrence": rule}),
        )
        .unwrap();
    }
}

#[test]
fn every_workday_is_judged_on_the_events_own_clock() {
    let mut f = fixture();
    // Friday 23:30 in New York is Saturday in Berlin; Saturday 00:30 in
    // Berlin is still Friday in UTC.
    store_event(
        &f,
        "friday@tca",
        "DTSTART;TZID=America/New_York:20261218T233000\r\n\
DTEND;TZID=America/New_York:20261218T234500\r\n",
    );
    store_event(
        &f,
        "saturday@tca",
        "DTSTART;TZID=Europe/Berlin:20261219T003000\r\n\
DTEND;TZID=Europe/Berlin:20261219T004500\r\n",
    );
    let rule = repeat_fields(workdays(RecurrenceEnd::Never));
    let friday = id(f.cal, "friday@tca", None);
    contract::update_event(&mut f.store, &friday, &rule, Scope::All, "Europe/Berlin").unwrap();
    let saturday = id(f.cal, "saturday@tca", None);
    let err =
        contract::update_event(&mut f.store, &saturday, &rule, Scope::All, "UTC").unwrap_err();
    assert_weekend_refusal(&err);
}

#[test]
fn every_workday_is_refused_where_the_edit_starts_the_series_on_a_weekend() {
    for (scope, start) in [
        // The Series' own start is a Saturday, the Occurrence a Monday.
        (Scope::All, "20261219"),
        // The new Series would start on the Saturday, the old one a Monday.
        (Scope::ThisAndFollowing, "20261214"),
    ] {
        let mut f = fixture();
        store_event(
            &f,
            "daily@tca",
            &format!("DTSTART:{start}T090000Z\r\nDTEND:{start}T091500Z\r\nRRULE:FREQ=DAILY\r\n"),
        );
        let at = match scope {
            Scope::All => "20261221T090000Z",
            _ => "20261219T090000Z",
        };
        let occurrence = id(f.cal, "daily@tca", Some(at));
        let rule = repeat_fields(workdays(RecurrenceEnd::Never));
        let err =
            contract::update_event(&mut f.store, &occurrence, &rule, scope, "UTC").unwrap_err();
        assert_weekend_refusal(&err);
        assert!(f.store.pending_changes().unwrap().is_empty());
    }
}

#[test]
fn a_workday_series_already_starting_on_a_weekend_takes_other_edits() {
    let mut f = fixture();
    store_event(
        &f,
        "imported@tca",
        "DTSTART:20261219T090000Z\r\nDTEND:20261219T091500Z\r\n\
RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR\r\n",
    );
    let occurrence = id(f.cal, "imported@tca", Some("20261221T090000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &fields(Some("Renamed"), None, None),
        Scope::All,
        "UTC",
    )
    .unwrap();
    assert!(raw_of(&f, "imported@tca").contains("SUMMARY:Renamed\r\n"));
}

#[test]
fn a_day_change_sent_with_the_workday_rule_keeps_monday_to_friday() {
    for (scope, days) in [
        // The Series moves from Monday to Tuesday with its Occurrence.
        (
            Scope::All,
            vec![
                "2026-12-15",
                "2026-12-16",
                "2026-12-17",
                "2026-12-18",
                "2026-12-21",
                "2026-12-22",
            ],
        ),
        // Monday and Tuesday stay; the rest starts anew on Thursday.
        (
            Scope::ThisAndFollowing,
            vec![
                "2026-12-14",
                "2026-12-15",
                "2026-12-17",
                "2026-12-18",
                "2026-12-21",
                "2026-12-22",
            ],
        ),
    ] {
        let mut f = fixture();
        store_event(&f, "workdays@tca", WORKDAY_SERIES);
        let occurrence = id(f.cal, "workdays@tca", Some("20261216T090000Z"));
        let edit = EventFields {
            recurrence: Some(RecurrenceChange::Set {
                rule: workdays(RecurrenceEnd::Never),
            }),
            ..fields(None, None, Some(("2026-12-17T09:00", "2026-12-17T09:15")))
        };
        contract::update_event(&mut f.store, &occurrence, &edit, scope, "UTC").unwrap();
        assert_eq!(
            days_of(&f, "Workdays", "2026-12-14", "2026-12-22", "UTC"),
            days,
            "{scope:?}"
        );
    }
}

#[test]
fn a_day_change_from_one_occurrence_on_keeps_the_count_of_workdays() {
    // The rule sent again unchanged goes on counting; a new count starts anew.
    for (count, total) in [(10, 10), (4, 6)] {
        let mut f = fixture();
        store_event(
            &f,
            "workdays@tca",
            &WORKDAY_SERIES.replace("WEEKLY;", "WEEKLY;COUNT=10;"),
        );
        let occurrence = id(f.cal, "workdays@tca", Some("20261216T090000Z"));
        let edit = EventFields {
            recurrence: Some(RecurrenceChange::Set {
                rule: workdays(RecurrenceEnd::Count { count }),
            }),
            ..fields(None, None, Some(("2026-12-17T09:00", "2026-12-17T09:15")))
        };
        contract::update_event(
            &mut f.store,
            &occurrence,
            &edit,
            Scope::ThisAndFollowing,
            "UTC",
        )
        .unwrap();
        let days = days_of(&f, "Workdays", "2026-12-14", "2027-01-17", "UTC");
        assert_eq!(days.len(), total, "{days:?}");
    }
}

#[test]
fn a_day_change_moves_the_end_date_of_a_workday_series_along() {
    let until = |date: &str| RecurrenceEnd::Until { date: date.into() };
    // 14 to 18 December, its Wednesday moved eight days, past the old end.
    for (scope, end, days) in [
        (
            Scope::All,
            until("2026-12-18"),
            vec!["2026-12-22", "2026-12-23", "2026-12-24", "2026-12-25"],
        ),
        (
            Scope::ThisAndFollowing,
            until("2026-12-18"),
            vec!["2026-12-14", "2026-12-15", "2026-12-24", "2026-12-25"],
        ),
        // An end date changed in the same save stays as it was entered.
        (
            Scope::All,
            until("2026-12-23"),
            vec!["2026-12-22", "2026-12-23"],
        ),
    ] {
        let mut f = fixture();
        store_event(
            &f,
            "workdays@tca",
            &WORKDAY_SERIES.replace("WEEKLY;", "WEEKLY;UNTIL=20261218T090000Z;"),
        );
        let occurrence = id(f.cal, "workdays@tca", Some("20261216T090000Z"));
        let edit = EventFields {
            recurrence: Some(RecurrenceChange::Set {
                rule: workdays(end),
            }),
            ..fields(None, None, Some(("2026-12-24T09:00", "2026-12-24T09:15")))
        };
        contract::update_event(&mut f.store, &occurrence, &edit, scope, "UTC").unwrap();
        assert_eq!(
            days_of(&f, "Workdays", "2026-12-14", "2027-01-10", "UTC"),
            days,
            "{scope:?}"
        );
    }
}

#[test]
fn every_workday_is_judged_on_the_start_the_edit_results_in() {
    for scope in [Scope::All, Scope::ThisAndFollowing] {
        // Monday's Occurrence moved to a weekend day, or to Friday 23:30 in
        // New York, which is Saturday in the Display zone.
        for (start, end, refused) in [
            ("2026-12-19T12:00", "2026-12-19T12:15", true),
            ("2026-12-20T12:00", "2026-12-20T12:15", true),
            ("2026-12-19T05:30", "2026-12-19T05:45", false),
        ] {
            let mut f = fixture();
            store_event(
                &f,
                "daily@tca",
                "DTSTART;TZID=America/New_York:20261214T090000\r\n\
DTEND;TZID=America/New_York:20261214T091500\r\nRRULE:FREQ=DAILY\r\n",
            );
            // The second Occurrence for a Split, the first for the Series.
            let at = match scope {
                Scope::All => "20261214T090000",
                _ => "20261215T090000",
            };
            let occurrence = id(f.cal, "daily@tca", Some(at));
            let edit = EventFields {
                recurrence: Some(RecurrenceChange::Set {
                    rule: workdays(RecurrenceEnd::Never),
                }),
                ..fields(None, None, Some((start, end)))
            };
            let result =
                contract::update_event(&mut f.store, &occurrence, &edit, scope, "Europe/Berlin");
            match result {
                Err(err) if refused => assert_weekend_refusal(&err),
                result => assert_eq!(result.is_err(), refused, "{scope:?} {start}: {result:?}"),
            }
        }
    }
}

#[test]
fn an_until_date_includes_that_days_occurrence_across_a_dst_change() {
    let mut f = fixture();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "Spring",
        "start": "2026-03-22T09:00",
        "end": "2026-03-22T10:00",
        "recurrence": {
            "freq": "weekly",
            "end": { "kind": "until", "date": "2026-03-29" }
        }
    }))
    .unwrap();
    let result = json_of(contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap());
    let uid = result["upserted"][0]["id"]["uid"].as_str().unwrap();
    // 09:00 on Mar 29 is CEST already: the bound is written in UTC.
    let raw = raw_of(&f, uid);
    assert!(raw.contains("UNTIL=20260329T070000Z\r\n"), "{raw}");
    let query = CalendarRangeQuery {
        from_date: "2026-03-20".into(),
        to_date: "2026-04-05".into(),
        calendar_ids: vec![f.cal.raw()],
        display_zone: "Europe/Berlin".into(),
    };
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    let shown: Vec<(&str, &str)> = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|occurrence| occurrence["title"] == "Spring")
        .map(|occurrence| {
            (
                occurrence["start"]["local"].as_str().unwrap(),
                occurrence["start"]["instantUtc"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            // The wall clock stays 09:00; the instant moves with the clock change.
            ("2026-03-22T09:00:00", "2026-03-22T08:00:00Z"),
            ("2026-03-29T09:00:00", "2026-03-29T07:00:00Z"),
        ]
    );
}

#[test]
fn an_until_is_written_in_each_events_own_clock() {
    let mut f = fixture();
    // All-day: a plain DATE.
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "Reports",
        "allDay": true,
        "start": "2026-12-18",
        "end": "2026-12-19",
        "recurrence": {
            "freq": "monthly",
            "end": { "kind": "until", "date": "2027-02-20" }
        }
    }))
    .unwrap();
    let result = json_of(contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap());
    let uid = result["upserted"][0]["id"]["uid"].as_str().unwrap();
    let raw = raw_of(&f, uid);
    assert!(raw.contains("UNTIL=20270220\r\n"), "{raw}");

    // Floating: the wall clock itself, with no Z.
    let href = "/dav/calendars/me/work/floating.ics";
    f.store
        .record_server_copy(f.cal, href, Some("\"1\""), FLOATING.as_bytes())
        .unwrap();
    let gym = id(f.cal, "floating@tca", None);
    contract::update_event(
        &mut f.store,
        &gym,
        &repeat_fields(repeat(
            RecurrenceFrequency::Weekly,
            1,
            None,
            RecurrenceEnd::Until {
                date: "2026-12-20".into(),
            },
        )),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let raw = raw_of(&f, "floating@tca");
    assert!(raw.contains("UNTIL=20261220T090000\r\n"), "{raw}");
}

/// The repeat summary of a detail as it crossed the IPC boundary, in the
/// core's English.
fn told(detail: &Value) -> String {
    serde_json::from_value::<RepeatSummary>(detail["recurrence"]["summary"].clone())
        .unwrap()
        .to_string()
}

#[test]
fn occurrence_detail_reads_the_rule_back_as_editable_or_as_a_summary() {
    let f = fixture();
    let detail = json_of(
        contract::get_occurrence(
            &f.store,
            &id(f.cal, "weekly@tca", Some("20261215T100000Z")),
            "UTC",
        )
        .unwrap(),
    );
    assert_eq!(
        detail["recurrence"]["rule"],
        json!({"freq": "weekly", "interval": 1, "end": {"kind": "count", "count": 4}})
    );
    assert_eq!(detail["recurrence"]["kind"], "editable");
    assert_eq!(told(&detail), "Weekly, 4 times");
    assert_eq!(
        detail["recurrence"]["effectiveWeekdays"],
        json!({"all": [2], "thisAndFollowing": [2]})
    );

    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:custom@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
RRULE:FREQ=MONTHLY;BYDAY=2MO;COUNT=3\r\n\
RDATE:20261220T100000Z,20261227T100000Z\r\nEXDATE:20270105T100000Z\r\n\
SUMMARY:Custom\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/custom.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    let detail = json_of(
        contract::get_occurrence(
            &f.store,
            &id(f.cal, "custom@tca", Some("20261215T100000Z")),
            "UTC",
        )
        .unwrap(),
    );
    assert_eq!(detail["recurrence"]["rule"], Value::Null);
    assert_eq!(detail["recurrence"]["kind"], "custom");
    assert_eq!(
        told(&detail),
        "Monthly on the 2nd Monday, 3 times, plus 2 extra dates, 1 excluded"
    );
}

#[test]
fn an_all_rule_edit_replaces_rule_dates_and_exclusions_but_keeps_overrides() {
    let mut f = mixed_series();
    let occurrence = id(f.cal, "mixed@tca", Some("20261215T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &repeat_fields(repeat(
            RecurrenceFrequency::Daily,
            1,
            None,
            RecurrenceEnd::Count { count: 3 },
        )),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let raw = raw_of(&f, "mixed@tca");
    assert!(raw.contains("RRULE:FREQ=DAILY;COUNT=3\r\n"), "{raw}");
    assert!(!raw.contains("RDATE"), "{raw}");
    assert!(!raw.contains("EXDATE"), "{raw}");
    // The Override stays in the resource, though the new rule no longer
    // generates its identity.
    assert!(raw.contains("RECURRENCE-ID:20261222T100000Z"), "{raw}");
    let query = CalendarRangeQuery {
        from_date: "2026-12-14".into(),
        to_date: "2026-12-22".into(),
        calendar_ids: vec![f.cal.raw()],
        display_zone: "UTC".into(),
    };
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    let titles: Vec<&str> = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|occurrence| occurrence["title"].as_str().unwrap())
        .filter(|title| title.starts_with("Mixed"))
        .collect();
    assert_eq!(titles, ["Mixed", "Mixed", "Mixed"]);
}

#[test]
fn this_and_following_rule_edit_bounds_the_head_and_repeats_the_tail_anew() {
    let mut f = fixture();
    let occurrence = id(f.cal, "weekly@tca", Some("20261222T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &repeat_fields(repeat(
            RecurrenceFrequency::Daily,
            1,
            None,
            RecurrenceEnd::Count { count: 3 },
        )),
        Scope::ThisAndFollowing,
        "UTC",
    )
    .unwrap();
    let head = raw_of(&f, "weekly@tca");
    assert!(head.contains("FREQ=WEEKLY"), "{head}");
    assert!(head.contains("UNTIL="), "{head}");
    let tail = f
        .store
        .local_events()
        .unwrap()
        .into_iter()
        .find(|local| {
            local.event.uid() != "weekly@tca"
                && String::from_utf8_lossy(&local.event.to_bytes()).contains("FREQ=DAILY")
        })
        .expect("the tail is its own Series");
    let tail_raw = String::from_utf8(tail.event.to_bytes()).unwrap();
    assert!(
        tail_raw.contains("DTSTART:20261222T100000Z\r\n"),
        "{tail_raw}"
    );
    assert!(
        tail_raw.contains("RRULE:FREQ=DAILY;COUNT=3\r\n"),
        "{tail_raw}"
    );
    let titles = weekly_titles(&f, f.cal);
    assert_eq!(titles.len(), 4, "{titles:?}");
}

/// The Sunday extra date of `mixed_series`, re-ruled weekly with no
/// weekday list at `scope`: the core resolves the day.
fn mixed_weekly(scope: Scope) -> Fixture {
    let mut f = mixed_series();
    let occurrence = id(f.cal, "mixed@tca", Some("20261220T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &repeat_fields(repeat(
            RecurrenceFrequency::Weekly,
            2,
            None,
            RecurrenceEnd::Never,
        )),
        scope,
        "UTC",
    )
    .unwrap();
    f
}

#[test]
fn an_untouched_weekly_edit_keeps_the_primarys_day_for_all() {
    // The Sunday extra date: its own day is not the Primary's Tuesday.
    let f = mixed_weekly(Scope::All);
    let raw = raw_of(&f, "mixed@tca");
    assert!(
        raw.contains("RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=TU\r\n"),
        "{raw}"
    );
}

#[test]
fn an_untouched_weekly_edit_takes_the_tails_day_for_this_and_following() {
    let f = mixed_weekly(Scope::ThisAndFollowing);
    let tail = f
        .store
        .local_events()
        .unwrap()
        .into_iter()
        .find(|local| {
            local.event.uid() != "mixed@tca"
                && String::from_utf8_lossy(&local.event.to_bytes()).contains("INTERVAL=2")
        })
        .expect("the tail is its own Series");
    let tail_raw = String::from_utf8(tail.event.to_bytes()).unwrap();
    // The tail starts at the cut, the Sunday extra date.
    assert!(
        tail_raw.contains("DTSTART:20261220T100000Z\r\n"),
        "{tail_raw}"
    );
    assert!(
        tail_raw.contains("RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=SU\r\n"),
        "{tail_raw}"
    );
}

#[test]
fn removing_the_rule_keeps_overrides_in_the_resource() {
    let mut f = fixture();
    let occurrence = id(f.cal, "weekly@tca", Some("20261215T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &EventFields {
            recurrence: Some(RecurrenceChange::Remove),
            ..fields(None, None, None)
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    let raw = raw_of(&f, "weekly@tca");
    assert!(!raw.contains("RRULE"), "{raw}");
    assert!(raw.contains("RECURRENCE-ID:20261222T100000Z"), "{raw}");
    // The individually edited Occurrence is kept and still shows: with no
    // rule left it is an Event of its own beside DTSTART.
    let mut titles = weekly_titles(&f, f.cal);
    titles.sort();
    assert_eq!(
        titles,
        vec![
            // The Primary is a plain one-off now: no recurrence identity.
            ("".into(), "Weekly".into()),
            ("20261222T100000Z".into(), "Weekly (moved)".into()),
        ]
    );
}

#[test]
fn a_rule_edit_is_never_scoped_to_one_occurrence() {
    let mut f = fixture();
    let occurrence = id(f.cal, "weekly@tca", Some("20261222T100000Z"));
    let err = contract::update_event(
        &mut f.store,
        &occurrence,
        &repeat_fields(repeat(
            RecurrenceFrequency::Daily,
            1,
            None,
            RecurrenceEnd::Never,
        )),
        Scope::ThisOne,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("whole Series"), "{err:?}");
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

#[test]
fn a_rule_is_validated_before_anything_is_queued() {
    let mut f = fixture();
    let occurrence = id(f.cal, "standup@tca", None);
    let daily =
        |interval, weekdays, end| repeat(RecurrenceFrequency::Daily, interval, weekdays, end);
    let weekly =
        |interval, weekdays, end| repeat(RecurrenceFrequency::Weekly, interval, weekdays, end);
    let rules = [
        daily(0, None, RecurrenceEnd::Never),
        daily(100, None, RecurrenceEnd::Never),
        daily(1, None, RecurrenceEnd::Count { count: 0 }),
        daily(1, None, RecurrenceEnd::Count { count: 1000 }),
        weekly(1, Some(vec![0]), RecurrenceEnd::Never),
        weekly(1, Some(vec![8]), RecurrenceEnd::Never),
        weekly(1, Some(vec![]), RecurrenceEnd::Never),
        daily(1, Some(vec![1]), RecurrenceEnd::Never),
        daily(
            1,
            None,
            RecurrenceEnd::Until {
                date: "not-a-date".into(),
            },
        ),
        daily(
            1,
            None,
            RecurrenceEnd::Until {
                date: "2026-12-13".into(),
            },
        ),
    ];
    for rule in rules {
        let err = contract::update_event(
            &mut f.store,
            &occurrence,
            &repeat_fields(rule),
            Scope::All,
            "UTC",
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{err:?}");
    }
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

#[test]
fn a_new_events_rule_end_is_refused_before_composing() {
    let mut f = fixture();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(),
        "title": "Too early",
        "start": "2026-12-18T13:00",
        "end": "2026-12-18T14:00",
        "recurrence": {
            "freq": "daily",
            "end": { "kind": "until", "date": "2026-12-17" }
        }
    }))
    .unwrap();
    let err = contract::create_event(&mut f.store, &new, "Europe/Berlin").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("before it starts"), "{err:?}");
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

#[test]
fn an_unrepresentable_rule_is_summarised_in_full() {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:sets@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
RRULE:FREQ=MONTHLY;BYDAY=FR;BYSETPOS=-1;COUNT=3\r\n\
SUMMARY:Last Friday\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/sets.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    let detail = json_of(
        contract::get_occurrence(
            &f.store,
            &id(f.cal, "sets@tca", Some("20261215T100000Z")),
            "UTC",
        )
        .unwrap(),
    );
    assert_eq!(detail["recurrence"]["rule"], Value::Null);
    assert_eq!(detail["recurrence"]["kind"], "custom");
    let summary = told(&detail);
    assert!(summary.contains("position -1"), "{summary}");
    assert!(summary.contains("3 times"), "{summary}");
}

/// Nothing a rule says is dropped from its sentence, however unusual.
#[test]
fn every_part_of_a_rule_is_told_in_words() {
    let f = fixture();
    for (rule, sentence) in [
        (
            "FREQ=SECONDLY;INTERVAL=90;COUNT=2",
            "Every 90 seconds, 2 times",
        ),
        ("FREQ=MINUTELY;COUNT=2", "Every minute, 2 times"),
        ("FREQ=DAILY;COUNT=1", "Daily, 1 time"),
        ("FREQ=HOURLY;COUNT=2", "Every hour, 2 times"),
        (
            "FREQ=MONTHLY;BYDAY=MO,TU;BYSETPOS=-1;COUNT=2",
            "Monthly on Mon, Tue, position -1, 2 times",
        ),
        (
            "FREQ=DAILY;UNTIL=20261220T100000Z",
            "Daily, until 20 Dec 2026",
        ),
        (
            "FREQ=DAILY;UNTIL=20261220T095900Z",
            "Daily, until 20 Dec 2026 at 09:59",
        ),
        ("FREQ=MONTHLY;BYDAY=-1TU", "Monthly on the last Tuesday"),
        (
            "FREQ=MONTHLY;BYDAY=-2TU",
            "Monthly on the 2nd-to-last Tuesday",
        ),
        (
            "FREQ=MONTHLY;BYDAY=3TU,1WE",
            "Monthly on the 3rd Tuesday, the 1st Wednesday",
        ),
        (
            "FREQ=MONTHLY;BYMONTHDAY=15,-1,-3",
            "Monthly on day 15, the last day, 3 days from the end",
        ),
        ("FREQ=YEARLY;BYMONTH=3,12", "Yearly in March, December"),
        (
            "FREQ=DAILY;BYHOUR=10,11;BYMINUTE=0,30;BYSECOND=0,15",
            "Daily, hours 10, 11, minutes 0, 30, seconds 0, 15",
        ),
        (
            "FREQ=YEARLY;BYYEARDAY=1,349",
            "Yearly, days of the year 1, 349",
        ),
        (
            "FREQ=YEARLY;BYWEEKNO=20,51;BYDAY=TU",
            "Yearly on Tue, weeks 20, 51",
        ),
        (
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=TU,SU;WKST=SU",
            "Every 2 weeks on Tue, Sun, weeks start Sunday",
        ),
        (
            "RSCALE=GREGORIAN;FREQ=MONTHLY;BYMONTHDAY=31;SKIP=BACKWARD",
            "Monthly on day 31, on the GREGORIAN calendar, moving an invalid date back",
        ),
        (
            "RSCALE=GREGORIAN;FREQ=MONTHLY;BYMONTHDAY=31;SKIP=FORWARD",
            "Monthly on day 31, on the GREGORIAN calendar, moving an invalid date forward",
        ),
        (
            "RSCALE=HEBREW;FREQ=YEARLY;BYMONTH=5L",
            "Yearly in May (leap), on the HEBREW calendar",
        ),
    ] {
        let raw = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:told@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
             RRULE:{rule}\r\nSUMMARY:Told\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        f.store
            .record_server_copy(
                f.cal,
                "/dav/calendars/me/work/told.ics",
                Some("\"1\""),
                raw.as_bytes(),
            )
            .unwrap();
        let occurrence = id(f.cal, "told@tca", Some("20261215T100000Z"));
        let detail = contract::get_occurrence(&f.store, &occurrence, "UTC");
        let told = detail.map(|detail| detail.recurrence.summary.to_string());
        assert_eq!(told.as_deref(), Ok(sentence), "{rule}");
    }
}

#[test]
fn a_repeat_change_at_an_extra_rdate_starts_the_tail_there() {
    let mut f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:extra@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=4\r\nRDATE:20261216T100000Z\r\n\
SUMMARY:Extra\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/extra.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    // Dec 16 is an RDATE between the rule's Dec 14 and Dec 21 Occurrences.
    let occurrence = id(f.cal, "extra@tca", Some("20261216T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &repeat_fields(repeat(
            RecurrenceFrequency::Daily,
            1,
            None,
            RecurrenceEnd::Count { count: 3 },
        )),
        Scope::ThisAndFollowing,
        "UTC",
    )
    .unwrap();
    let tail = f
        .store
        .local_events()
        .unwrap()
        .into_iter()
        .find(|local| {
            local.event.uid() != "extra@tca"
                && String::from_utf8_lossy(&local.event.to_bytes()).contains("FREQ=DAILY")
        })
        .expect("the tail is its own Series");
    let tail_raw = String::from_utf8(tail.event.to_bytes()).unwrap();
    // The new rule starts at the cut, not the next rule Occurrence.
    assert!(
        tail_raw.contains("DTSTART:20261216T100000Z\r\n"),
        "{tail_raw}"
    );
    assert!(
        tail_raw.contains("DTEND:20261216T110000Z\r\n"),
        "{tail_raw}"
    );
    assert!(
        tail_raw.contains("RRULE:FREQ=DAILY;COUNT=3\r\n"),
        "{tail_raw}"
    );

    let query = CalendarRangeQuery {
        from_date: "2026-12-14".into(),
        to_date: "2026-12-20".into(),
        calendar_ids: vec![f.cal.raw()],
        display_zone: "UTC".into(),
    };
    let range = json_of(contract::get_calendar_range(&f.store, &query).unwrap());
    let starts: Vec<&str> = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|occurrence| occurrence["title"] == "Extra")
        .map(|occurrence| occurrence["start"]["local"].as_str().unwrap())
        .collect();
    assert_eq!(
        starts,
        [
            "2026-12-14T10:00:00",
            "2026-12-16T10:00:00",
            "2026-12-17T10:00:00",
            "2026-12-18T10:00:00",
        ]
    );
}

fn extra_date_fixture() -> Fixture {
    let f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:extra@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=4\r\nRDATE:20261216T100000Z\r\n\
SUMMARY:Extra\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/extra.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    f
}

#[test]
fn a_repeat_ending_at_an_extra_rdate_passes_preflight() {
    let mut f = extra_date_fixture();
    // Dec 16 is an RDATE between the rule's Dec 14 and Dec 21 Occurrences:
    // the preflight must reanchor the tail to it exactly as queueing does,
    // or the valid "ends on Dec 16" rule is refused before it is queued.
    let occurrence = id(f.cal, "extra@tca", Some("20261216T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &repeat_fields(repeat(
            RecurrenceFrequency::Daily,
            1,
            None,
            RecurrenceEnd::Until {
                date: "2026-12-16".into(),
            },
        )),
        Scope::ThisAndFollowing,
        "UTC",
    )
    .unwrap();
}

#[test]
fn a_repeat_change_with_a_move_does_not_shift_the_replaced_rule() {
    let mut f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:monthly@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\n\
RRULE:FREQ=MONTHLY;BYDAY=2MO;COUNT=3\r\nSUMMARY:Monthly\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/monthly.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    let occurrence = id(f.cal, "monthly@tca", None);
    let mut changes = fields(None, None, Some(("2026-12-15T11:00", "2026-12-15T12:00")));
    changes.recurrence = Some(RecurrenceChange::Set {
        rule: repeat(RecurrenceFrequency::Daily, 1, None, RecurrenceEnd::Never),
    });
    // Moving Monday to Tuesday cannot translate the ordinal BYDAY=2MO, but
    // the rule is replaced anyway: the old rule must not reject the save.
    contract::update_event(&mut f.store, &occurrence, &changes, Scope::All, "UTC").unwrap();
    let raw = raw_of(&f, "monthly@tca");
    assert!(raw.contains("RRULE:FREQ=DAILY\r\n"), "{raw}");
}

#[test]
fn a_repeat_change_at_a_period_rdate_keeps_its_duration() {
    let mut f = fixture();
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:period@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=4\r\nRDATE;VALUE=PERIOD:20261216T100000Z/20261216T130000Z\r\n\
SUMMARY:Period\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/period.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    let occurrence = id(f.cal, "period@tca", Some("20261216T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &repeat_fields(repeat(
            RecurrenceFrequency::Daily,
            1,
            None,
            RecurrenceEnd::Never,
        )),
        Scope::ThisAndFollowing,
        "UTC",
    )
    .unwrap();
    let tail = f
        .store
        .local_events()
        .unwrap()
        .into_iter()
        .find(|local| {
            local.event.uid() != "period@tca"
                && String::from_utf8_lossy(&local.event.to_bytes()).contains("FREQ=DAILY")
        })
        .expect("the tail is its own Series");
    let tail_raw = String::from_utf8(tail.event.to_bytes()).unwrap();
    // The selected RDATE period ran three hours, not the Primary's one.
    assert!(
        tail_raw.contains("DTSTART:20261216T100000Z\r\n"),
        "{tail_raw}"
    );
    assert!(
        tail_raw.contains("DTEND:20261216T130000Z\r\n"),
        "{tail_raw}"
    );
}

#[test]
fn a_repeat_change_at_the_last_period_rdate_keeps_its_duration() {
    let mut f = fixture();
    // The period is the last Occurrence, after the rule has ended: the tail
    // starts at the cut itself, so the reanchor has nothing to move but
    // must still keep the period's three hours.
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:last@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=2\r\nRDATE;VALUE=PERIOD:20261228T100000Z/20261228T130000Z\r\n\
SUMMARY:Last\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/last.ics",
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    let occurrence = id(f.cal, "last@tca", Some("20261228T100000Z"));
    contract::update_event(
        &mut f.store,
        &occurrence,
        &repeat_fields(repeat(
            RecurrenceFrequency::Daily,
            1,
            None,
            RecurrenceEnd::Never,
        )),
        Scope::ThisAndFollowing,
        "UTC",
    )
    .unwrap();
    let tail = f
        .store
        .local_events()
        .unwrap()
        .into_iter()
        .find(|local| {
            local.event.uid() != "last@tca"
                && String::from_utf8_lossy(&local.event.to_bytes()).contains("FREQ=DAILY")
        })
        .expect("the tail is its own Series");
    let tail_raw = String::from_utf8(tail.event.to_bytes()).unwrap();
    assert!(
        tail_raw.contains("DTSTART:20261228T100000Z\r\n"),
        "{tail_raw}"
    );
    assert!(
        tail_raw.contains("DTEND:20261228T130000Z\r\n"),
        "{tail_raw}"
    );
}

// ---- The Reminder projection (#328) ----

/// A minute-aligned instant `minutes` from now. The projection's horizon is
/// relative to the clock, so projection tests must be too.
fn from_now(minutes: i64) -> jiff::Timestamp {
    let at = jiff::Timestamp::now().as_second() + minutes * 60;
    jiff::Timestamp::from_second(at - at.rem_euclid(60)).unwrap()
}

/// An instant as iCalendar writes it.
fn ical_instant(at: jiff::Timestamp) -> String {
    at.strftime("%Y%m%dT%H%M%SZ").to_string()
}

/// An instant as the Reminder contract takes it.
fn due_instant(at: jiff::Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn minutes(at: jiff::Timestamp, minutes: i64) -> jiff::Timestamp {
    at.checked_add(jiff::SignedDuration::from_secs(minutes * 60))
        .unwrap()
}

fn record(f: &Fixture, href: &str, raw: &str) {
    f.store
        .record_server_copy(f.cal, href, Some("\"1\""), raw.as_bytes())
        .unwrap();
}

/// A timed UTC Event with one alarm `before` minutes before its start.
fn alarm_event(uid: &str, start: jiff::Timestamp, before: i64, extra: &str) -> String {
    let end = minutes(start, 60);
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{uid}\r\n{extra}\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder\r\nTRIGGER:-PT{before}M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(end)
    )
}

fn due(
    f: &Fixture,
    from: jiff::Timestamp,
    to: jiff::Timestamp,
    zone: &str,
) -> Vec<contract::ReminderView> {
    contract::get_due_reminders(&f.store, &due_instant(from), &due_instant(to), zone).unwrap()
}

/// A one-minute window around `at`.
fn around(f: &Fixture, at: jiff::Timestamp, zone: &str) -> Vec<contract::ReminderView> {
    due(f, minutes(at, -1), minutes(at, 1), zone)
}

#[test]
fn a_pending_edit_reshapes_a_projected_reminder() {
    let mut f = fixture();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/alarm.ics",
        &alarm_event("alarm@tca", start, 10, ""),
    );
    let trigger = minutes(start, -10);
    assert_eq!(around(&f, trigger, "UTC").len(), 1);

    let occurrence = id(f.cal, "alarm@tca", None);
    // Remove the alarm: the projected firing must go with it.
    contract::update_event(
        &mut f.store,
        &occurrence,
        &EventFields {
            reminders: Some(vec![]),
            ..Default::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    assert!(around(&f, trigger, "UTC").is_empty());

    // Move it: only the new trigger is due.
    contract::update_event(
        &mut f.store,
        &occurrence,
        &EventFields {
            reminders: Some(vec![30, 5]),
            ..Default::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    assert!(around(&f, trigger, "UTC").is_empty());
    assert_eq!(around(&f, minutes(start, -5), "UTC").len(), 1);

    // Discarding every queued change restores the server copy's alarm.
    let changes: Vec<_> = f
        .store
        .pending_changes()
        .unwrap()
        .into_iter()
        .map(|change| change.id)
        .collect();
    for change in changes {
        contract::discard_pending_change(&mut f.store, change.raw()).unwrap();
    }
    assert_eq!(around(&f, trigger, "UTC").len(), 1);
}

#[test]
fn a_projected_reminder_follows_a_sync_arrival_and_a_reverted_conflict() {
    let mut f = fixture();
    let start = from_now(90);
    let href = "/dav/calendars/me/work/synced.ics";
    let trigger = minutes(start, -10);
    record(&f, href, &alarm_event("synced@tca", start, 10, ""));
    assert_eq!(around(&f, trigger, "UTC").len(), 1);

    // A server copy arriving via sync replaces the bytes and the alarm.
    let later = minutes(start, 20);
    record(&f, href, &alarm_event("synced@tca", later, 10, ""));
    assert!(around(&f, trigger, "UTC").is_empty());
    assert_eq!(around(&f, minutes(later, -10), "UTC").len(), 1);

    // A Pending edit conflicts; while it does, the local view still shows.
    let occurrence = id(f.cal, "synced@tca", None);
    contract::update_event(
        &mut f.store,
        &occurrence,
        &EventFields {
            reminders: Some(vec![]),
            ..Default::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    let change = f.store.pending_changes().unwrap().last().unwrap().id;
    f.store.mark_conflict(change, "server-changed").unwrap();
    assert!(around(&f, minutes(later, -10), "UTC").is_empty());

    // Reverting it stands the server copy back, firings and all.
    f.store.mark_reverted(change).unwrap();
    assert_eq!(around(&f, minutes(later, -10), "UTC").len(), 1);
}

#[test]
fn an_override_moves_its_occurrences_reminder() {
    let f = fixture();
    let start = from_now(120);
    let moved = minutes(start, 90);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=DAILY;COUNT=2\r\nSUMMARY:Daily\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:{}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Moved\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 60)),
        ical_instant(start),
        ical_instant(moved),
        ical_instant(minutes(moved, 60)),
    );
    record(&f, "/dav/calendars/me/work/series.ics", &raw);

    // The Override moved the first Occurrence: the alarm follows it there.
    assert!(around(&f, minutes(start, -10), "UTC").is_empty());
    assert_eq!(around(&f, minutes(moved, -10), "UTC").len(), 1);
}

#[test]
fn a_cancelled_occurrence_and_a_declined_invitation_produce_no_reminder() {
    let f = fixture();
    let start = from_now(120);
    // A cancelled Override keeps the Series' alarm but must not fire.
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:cancelled@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Gone\r\nSTATUS:CANCELLED\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 60)),
    );
    record(&f, "/dav/calendars/me/work/cancelled.ics", &raw);
    assert!(around(&f, minutes(start, -10), "UTC").is_empty());

    // An Invitation the user declined is quiet too.
    let seen = minutes(start, 30);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:declined@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Declined\r\n\
ORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=DECLINED:mailto:me@example.org\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(seen),
        ical_instant(minutes(seen, 60)),
    );
    record(&f, "/dav/calendars/me/work/declined.ics", &raw);
    assert!(around(&f, minutes(seen, -10), "UTC").is_empty());
}

/// A Reminder stays quiet for the same reasons whichever way it is found:
/// from the projection (soon), by expansion (past its horizon) or Snoozed.
#[test]
fn a_reminder_nobody_needs_stays_quiet_however_it_is_found() {
    for start in [from_now(120), from_now(400 * 24 * 60)] {
        let mut f = fixture();
        let trigger = minutes(start, -10);
        let snoozed_to = minutes(start, 5);
        let after_the_end = minutes(start, 90);
        let answered = |address: &str| {
            format!(
                "ORGANIZER:mailto:chair@example.org\r\n\
                 ATTENDEE;PARTSTAT=DECLINED:mailto:{address}\r\n"
            )
        };
        let events = [
            ("cancelled", "STATUS:CANCELLED\r\n".to_owned()),
            ("declined", answered("me@example.org")),
            ("dismissed", String::new()),
            ("their-decline", answered("you@example.org")),
            ("wanted", String::new()),
        ];
        let keep = |uid: &str, extra: &str| {
            record(
                &f,
                &format!("/dav/calendars/me/work/{uid}.ics"),
                &alarm_event(uid, start, 10, extra),
            );
        };
        let snooze = |uid: &str, until: jiff::Timestamp| {
            contract::snooze_reminder(
                &f.store,
                f.cal.raw(),
                uid,
                None,
                &due_instant(trigger),
                &due_instant(until),
            )
            .unwrap();
        };
        let found = |at: jiff::Timestamp| -> Vec<String> {
            let found = around(&f, at, "UTC").into_iter();
            found.map(|reminder| reminder.uid).collect()
        };
        for (uid, extra) in &events {
            keep(uid, extra);
        }
        let dismiss = || {
            contract::dismiss_reminder(
                &f.store,
                f.cal.raw(),
                "dismissed",
                None,
                &due_instant(trigger),
            )
            .unwrap();
        };
        dismiss();
        assert_eq!(found(trigger), ["their-decline", "wanted"], "{start}");

        for (uid, _) in &events {
            snooze(uid, snoozed_to);
        }
        // The Snooze took the place of the Dismiss.
        dismiss();
        assert!(found(trigger).is_empty(), "{start}: Snoozed past it");
        assert_eq!(found(snoozed_to), ["their-decline", "wanted"], "{start}");

        // A Snooze that outlasts its Event has nothing left to remind of.
        snooze("wanted", after_the_end);
        assert!(found(after_the_end).is_empty(), "{start}");

        contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap();
        assert!(found(snoozed_to).is_empty(), "{start}: disabled");
        contract::set_calendar_disabled(&f.store, f.cal.raw(), false).unwrap();
        assert_eq!(found(snoozed_to), ["their-decline"], "{start}: enabled");

        f.store.mark_calendar_gone(f.cal).unwrap();
        assert!(
            around(&f, snoozed_to, "UTC").is_empty(),
            "{start}: Gone from the server"
        );
    }
}

/// A pass finds the Reminders in its own window, and none beyond the window
/// its source was read for.
#[test]
fn a_pass_keeps_to_its_window_and_to_what_was_read() {
    for start in [from_now(120), from_now(400 * 24 * 60)] {
        let f = fixture();
        for (uid, before) in [("first", 30), ("second", 20), ("third", 10)] {
            record(
                &f,
                &format!("/dav/calendars/me/work/{uid}.ics"),
                &alarm_event(uid, start, before, ""),
            );
        }
        let source = contract::ReminderSource::read(
            &f.store,
            &due_instant(minutes(start, -35)),
            &due_instant(minutes(start, -15)),
            "UTC",
        )
        .unwrap();
        let found = |from: i64, to: i64| -> Vec<String> {
            let found = source.due_in(minutes(start, from), minutes(start, to));
            found.unwrap().into_iter().map(|one| one.uid).collect()
        };
        assert_eq!(found(-35, -25), ["first"], "{start}");
        assert_eq!(found(-25, -15), ["second"], "{start}");
        assert_eq!(found(-25, 0), ["second"], "{start}: read up to -15 only");
    }
}

/// A Reminder at the end of its Event comes too late to be shown.
#[test]
fn a_reminder_at_the_end_of_its_event_stays_quiet() {
    for start in [from_now(120), from_now(400 * 24 * 60)] {
        let f = fixture();
        let raw = alarm_event("late", start, 10, "").replace("TRIGGER:-PT10M", "TRIGGER:PT60M");
        record(&f, "/dav/calendars/me/work/late.ics", &raw);
        let end = minutes(start, 60);
        assert!(around(&f, end, "UTC").is_empty(), "{start}");
        let source = contract::ReminderSource::read(
            &f.store,
            &due_instant(minutes(end, -1)),
            &due_instant(minutes(end, 1)),
            "UTC",
        )
        .unwrap();
        let before_the_end = source
            .due_in_ending_by(minutes(end, -1), minutes(end, 1), minutes(end, -1))
            .unwrap();
        assert_eq!(
            before_the_end.len(),
            1,
            "{start}: the Event is not over yet"
        );
    }
}

#[test]
fn floating_and_all_day_firings_answer_the_same_in_two_display_zones() {
    let f = fixture();
    let day = jiff::tz::TimeZone::UTC
        .to_datetime(jiff::Timestamp::now())
        .date()
        .tomorrow()
        .unwrap();
    let date = day.strftime("%Y%m%d").to_string();
    // A Floating Event at 10:00 and an All-day Event, both with an alarm.
    let floating = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:floating@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{date}T100000\r\nDTEND:{date}T110000\r\nSUMMARY:Floating\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    record(&f, "/dav/calendars/me/work/floating.ics", &floating);
    let all_day = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:allday-alarm@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART;VALUE=DATE:{date}\r\nDTEND;VALUE=DATE:{}\r\nSUMMARY:Offsite\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        day.tomorrow().unwrap().strftime("%Y%m%d"),
    );
    record(&f, "/dav/calendars/me/work/allday-alarm.ics", &all_day);

    let resolve = |date: jiff::civil::Date, hour: i8, zone: &str| {
        jiff::tz::TimeZone::get(zone)
            .unwrap()
            .to_ambiguous_timestamp(date.at(hour, 0, 0, 0))
            .compatible()
            .unwrap()
    };
    for zone in ["UTC", "Asia/Tokyo"] {
        let floating_trigger = resolve(day, 9, zone) + jiff::SignedDuration::from_secs(50 * 60);
        let found = around(&f, floating_trigger, zone);
        assert_eq!(found.len(), 1, "{zone}: {found:?}");
        assert_eq!(found[0].uid, "floating@tca");
        assert_eq!(
            found[0].start_at.as_deref(),
            Some(due_instant(resolve(day, 10, zone)).as_str()),
            "{zone}"
        );
        let all_day_trigger = resolve(day, 0, zone);
        let found = around(&f, minutes(all_day_trigger, -10), zone);
        assert_eq!(found.len(), 1, "{zone}: {found:?}");
        assert_eq!(found[0].uid, "allday-alarm@tca");
        assert_eq!(
            found[0].start_at.as_deref(),
            Some(due_instant(all_day_trigger).as_str()),
            "{zone}"
        );
    }
}

#[test]
fn a_disabled_calendar_suppresses_and_restores_projected_reminders() {
    let f = fixture();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/toggle.ics",
        &alarm_event("toggle@tca", start, 10, ""),
    );
    let trigger = minutes(start, -10);
    assert_eq!(around(&f, trigger, "UTC").len(), 1);

    contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap();
    assert!(around(&f, trigger, "UTC").is_empty());

    contract::set_calendar_disabled(&f.store, f.cal.raw(), false).unwrap();
    assert_eq!(around(&f, trigger, "UTC").len(), 1);
}

#[test]
fn windows_outside_the_materialised_horizon_and_an_ended_series_still_answer() {
    let f = fixture();
    // An unbounded daily Series, both older than retention and running on.
    let start = from_now(-400 * 24 * 60);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:forever@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=DAILY\r\nSUMMARY:Forever\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 30)),
    );
    record(&f, "/dav/calendars/me/work/forever.ics", &raw);
    // Far ahead, past the horizon: resolved by expansion, still correct.
    let far = from_now(400 * 24 * 60);
    assert_eq!(around(&f, minutes(far, -10), "UTC").len(), 1);
    // Older than retention: same.
    let old = from_now(-399 * 24 * 60);
    assert_eq!(around(&f, minutes(old, -10), "UTC").len(), 1);

    // A Series that ended must not invent firings (its own store: the
    // unbounded one above fires every day).
    let f = fixture();
    let ended = from_now(-5 * 24 * 60);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:ended@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Ended\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(ended),
        ical_instant(minutes(ended, 30)),
    );
    record(&f, "/dav/calendars/me/work/ended.ics", &raw);
    // Its three Occurrences happened; a fourth would be a phantom.
    assert!(around(&f, minutes(ended, 3 * 24 * 60 - 10), "UTC").is_empty());
}

#[test]
fn delivered_fields_match_the_expansion_path() {
    let f = fixture();
    let start = from_now(120);
    let raw = alarm_event(
        "fields@tca",
        start,
        10,
        "LOCATION:Room 1\r\nDESCRIPTION:Join https://meet.jitsi.example/planning here\r\n",
    );
    record(&f, "/dav/calendars/me/work/fields.ics", &raw);
    let found = around(&f, minutes(start, -10), "UTC");
    assert_eq!(found.len(), 1);
    let one = &found[0];
    assert_eq!(one.title, "fields@tca");
    assert_eq!(one.location.as_deref(), Some("Room 1"));
    assert_eq!(
        one.meeting_url.as_deref(),
        Some("https://meet.jitsi.example/planning")
    );
    assert_eq!(one.start_at.as_deref(), Some(due_instant(start).as_str()));
    assert_eq!(
        one.end_at.as_deref(),
        Some(due_instant(minutes(start, 60)).as_str())
    );
}

#[test]
fn meeting_links_are_found_wherever_an_event_carries_them() {
    let room = "https://meet.jit.si/Planning";
    let long = "https://meet.jit.si/ARoomNameSoLongThatTheServerFoldsItOntoASecondLine";
    let (head, tail) = long.split_at(50);
    for (lines, expected) in [
        (format!("LOCATION:{room}\r\n"), Some(room)),
        (format!("LOCATION:Online {room}\r\n"), Some(room)),
        (format!("LOCATION;LANGUAGE=en:{room}\r\n"), Some(room)),
        (format!("URL:{room}\r\n"), Some(room)),
        (
            format!("CONFERENCE;VALUE=URI;FEATURE=VIDEO:{room}\r\n"),
            Some(room),
        ),
        (
            format!("DESCRIPTION:Agenda\\n{room}\\nBring notes\r\n"),
            Some(room),
        ),
        (format!("DESCRIPTION:Join ({room}).\r\n"), Some(room)),
        (
            format!("DESCRIPTION:<a href=\"{room}\">Join</a>\r\n"),
            Some(room),
        ),
        (
            format!("DESCRIPTION:Join {head}\r\n {tail}\\nBring notes\r\n"),
            Some(long),
        ),
        (
            format!("DESCRIPTION:See https://example.org/agenda then {room}\r\n"),
            Some(room),
        ),
        (
            "LOCATION:https://jitsi.example.org/planning\r\n".into(),
            Some("https://jitsi.example.org/planning"),
        ),
        (
            "LOCATION:https://teams.microsoft.com/l/meetup-join/1\r\n".into(),
            Some("https://teams.microsoft.com/l/meetup-join/1"),
        ),
        // As Teams writes its invitations: the link hugs the text before it.
        (
            "DESCRIPTION:Join the meeting now<https://teams.microsoft.com/meet/1?p=a>\\n\r\n"
                .into(),
            Some("https://teams.microsoft.com/meet/1?p=a"),
        ),
        (
            "LOCATION:Online https://meet.jit.si/Anna's(Room)Two\r\n".into(),
            Some("https://meet.jit.si/Anna's(Room)Two"),
        ),
        (
            format!("DESCRIPTION:<a href='{room}'>Join</a>\r\n"),
            Some(room),
        ),
        (format!("DESCRIPTION:Join:[{room}]\r\n"), Some(room)),
        (
            "LOCATION:https://meet.example.org/planning\r\n".into(),
            Some("https://meet.example.org/planning"),
        ),
        (
            "DESCRIPTION:Join https://meet.jit.si/A\\,B\\;C\\, then wait\r\n".into(),
            Some("https://meet.jit.si/A,B;C"),
        ),
        ("LOCATION:https://example.org/meet.html\r\n".into(), None),
        ("LOCATION:https://example.org/room\r\n".into(), None),
        ("LOCATION:http://meet.jit.si/Planning\r\n".into(), None),
    ] {
        let f = fixture();
        let start = from_now(120);
        record(
            &f,
            "/dav/calendars/me/work/link.ics",
            &alarm_event("link@tca", start, 10, &lines),
        );
        let found = around(&f, minutes(start, -10), "UTC");
        assert_eq!(found.len(), 1, "{lines}");
        assert_eq!(found[0].meeting_url.as_deref(), expected, "{lines}");
    }
}

#[test]
fn each_occurrence_offers_its_own_meeting_link() {
    let f = fixture();
    let start = from_now(120);
    let day = |n: i64| minutes(start, n * 24 * 60);
    let part = |n: i64, lines: String| {
        format!(
            "BEGIN:VEVENT\r\nUID:rooms@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Rooms\r\n{lines}\
             BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder\r\n\
             TRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VEVENT\r\n",
            ical_instant(day(n)),
            ical_instant(minutes(day(n), 60)),
        )
    };
    let named = |n: i64| format!("RECURRENCE-ID:{}\r\n", ical_instant(day(n)));
    // Written first, so its link leads the file.
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{}{}{}{}END:VCALENDAR\r\n",
        part(1, named(1) + "LOCATION:https://meet.jit.si/Other\r\n"),
        part(
            0,
            "RRULE:FREQ=DAILY;COUNT=4\r\nLOCATION:Online\r\n\
             DESCRIPTION:https://meet.jit.si/Usual\r\n"
                .into()
        ),
        part(2, named(2) + "DESCRIPTION:In person\r\n"),
        part(3, named(3) + "LOCATION:Online\r\n"),
    );
    record(&f, "/dav/calendars/me/work/rooms.ics", &raw);
    for (n, expected) in [
        (0, Some("https://meet.jit.si/Usual")),
        (1, Some("https://meet.jit.si/Other")),
        (2, None),
        // Without a Description of its own it shows the Series'.
        (3, Some("https://meet.jit.si/Usual")),
    ] {
        let at = minutes(day(n), -10);
        let found = around(&f, at, "UTC");
        assert_eq!(found.len(), 1, "day {n}");
        assert_eq!(
            found[0].meeting_url.as_deref(),
            expected,
            "Reminder, day {n}"
        );
        let occurrence = id(f.cal, "rooms@tca", found[0].recurrence_id.as_deref());
        assert_eq!(
            detail_of(&f, &occurrence)["meetingUrl"].as_str(),
            expected,
            "popover, day {n}"
        );
        contract::snooze_reminder(
            &f.store,
            f.cal.raw(),
            "rooms@tca",
            occurrence.recurrence_id.as_deref(),
            &due_instant(at),
            &due_instant(minutes(at, 5)),
        )
        .unwrap();
        let snoozed = around(&f, minutes(at, 5), "UTC");
        assert_eq!(snoozed.len(), 1, "snoozed, day {n}");
        assert_eq!(
            snoozed[0].meeting_url.as_deref(),
            expected,
            "snoozed, day {n}"
        );
    }
}

#[test]
fn snoozing_dismissing_and_firing_settle_a_projected_reminder() {
    let f = fixture();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/acted.ics",
        &alarm_event("acted@tca", start, 10, ""),
    );
    let trigger = minutes(start, -10);
    assert_eq!(around(&f, trigger, "UTC").len(), 1);

    contract::snooze_reminder(
        &f.store,
        f.cal.raw(),
        "acted@tca",
        None,
        &due_instant(trigger),
        &due_instant(minutes(trigger, 5)),
    )
    .unwrap();
    assert!(around(&f, trigger, "UTC").is_empty());
    assert_eq!(around(&f, minutes(trigger, 5), "UTC").len(), 1);

    contract::dismiss_reminder(
        &f.store,
        f.cal.raw(),
        "acted@tca",
        None,
        &due_instant(trigger),
    )
    .unwrap();
    assert!(around(&f, minutes(trigger, 5), "UTC").is_empty());
}

/// The same Event, with the same Reminder, in a second Calendar of the
/// fixture's Account: hidden `f.cal` holds one copy, the visible
/// returned Calendar the other.
fn copied_to_a_visible_calendar(f: &Fixture, uid: &str, start: jiff::Timestamp) -> CalendarId {
    let shared = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/shared/", "Shared")
        .unwrap();
    let raw = alarm_event(uid, start, 10, "");
    record(f, &format!("/dav/calendars/me/work/{uid}.ics"), &raw);
    f.store
        .record_server_copy(
            shared,
            &format!("/dav/calendars/me/shared/{uid}.ics"),
            Some("\"1\""),
            raw.as_bytes(),
        )
        .unwrap();
    contract::set_calendar_hidden(&f.store, f.cal.raw(), true).unwrap();
    shared
}

#[test]
fn an_event_in_two_calendars_reminds_once_from_the_visible_one_and_acts_on_both() {
    let f = fixture();
    let start = from_now(120);
    let shared = copied_to_a_visible_calendar(&f, "copied@tca", start);
    let trigger = minutes(start, -10);
    let shown = around(&f, trigger, "UTC");
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].calendar_id, shared.raw());

    // Snoozed from the visible copy: the hidden copy does not fire at
    // the original trigger instead, and the Snooze comes back once.
    contract::snooze_reminder(
        &f.store,
        shared.raw(),
        "copied@tca",
        None,
        &due_instant(trigger),
        &due_instant(minutes(trigger, 5)),
    )
    .unwrap();
    assert!(around(&f, trigger, "UTC").is_empty());
    let snoozed = around(&f, minutes(trigger, 5), "UTC");
    assert_eq!(snoozed.len(), 1);
    assert_eq!(snoozed[0].calendar_id, shared.raw());

    contract::dismiss_reminder(
        &f.store,
        shared.raw(),
        "copied@tca",
        None,
        &due_instant(trigger),
    )
    .unwrap();
    assert!(around(&f, minutes(trigger, 5), "UTC").is_empty());
}

#[test]
fn settling_a_reminder_shown_once_for_two_calendars_settles_both() {
    let f = fixture();
    let start = from_now(120);
    let shared = copied_to_a_visible_calendar(&f, "caught@tca", start);
    let trigger = minutes(start, -10);
    // Only the hidden copy was snoozed (before both were settled
    // together): at catch-up its Snooze and the visible copy's firing
    // are due in the same window.
    f.store
        .set_reminder_action(
            f.cal,
            "caught@tca",
            "",
            trigger.as_second(),
            "snooze",
            Some(minutes(trigger, 5).as_second()),
        )
        .unwrap();
    let from = due_instant(minutes(trigger, -1));
    let to = due_instant(minutes(trigger, 6));
    let source = contract::ReminderSource::read(&f.store, &from, &to, "UTC").unwrap();
    let planned = source.due().unwrap();
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].calendar_id, shared.raw());
    let _settled = source.settle(&f.store, &planned[0]).unwrap();
    for calendar in [f.cal, shared] {
        let action = f
            .store
            .reminder_action(calendar, "caught@tca", "", trigger.as_second())
            .unwrap()
            .expect("an action is recorded");
        assert_eq!(action.action, "fired", "{calendar:?}");
    }
    assert!(due(&f, minutes(trigger, -1), minutes(trigger, 6), "UTC").is_empty());
}

#[test]
fn a_copy_settled_in_one_calendar_settles_the_reminder_in_all() {
    let start = from_now(120);
    let trigger = minutes(start, -10);
    let record =
        |f: &Fixture, calendar: CalendarId, uid: &str, action: &str, until: Option<i64>| {
            f.store
                .set_reminder_action(calendar, uid, "", trigger.as_second(), action, until)
                .unwrap();
        };
    let snoozed_to = Some(minutes(trigger, 5).as_second());

    // Dismissed in one Calendar: another's due Snooze stays quiet.
    let f = fixture();
    let shared = copied_to_a_visible_calendar(&f, "dismissed@tca", start);
    record(&f, f.cal, "dismissed@tca", "snooze", snoozed_to);
    record(&f, shared, "dismissed@tca", "dismiss", None);
    assert!(due(&f, minutes(trigger, -1), minutes(trigger, 6), "UTC").is_empty());

    // Shown from one Calendar: a copy without a record (synced in later)
    // does not fire again at the trigger.
    let f = fixture();
    copied_to_a_visible_calendar(&f, "shown@tca", start);
    record(&f, f.cal, "shown@tca", "fired", None);
    assert!(around(&f, trigger, "UTC").is_empty());

    // Snoozed in one Calendar: no copy fires at the trigger, and the
    // Snooze comes back once.
    let f = fixture();
    copied_to_a_visible_calendar(&f, "later@tca", start);
    record(&f, f.cal, "later@tca", "snooze", snoozed_to);
    assert!(around(&f, trigger, "UTC").is_empty());
    assert_eq!(around(&f, minutes(trigger, 5), "UTC").len(), 1);
}

#[test]
fn a_snooze_lasts_five_minutes_but_never_past_the_start() {
    let now: jiff::Timestamp = "2026-12-14T09:50:00Z".parse().unwrap();
    let deadline = |start: Option<&str>| contract::snooze_deadline(start, now).to_string();
    assert_eq!(deadline(None), "2026-12-14T09:55:00Z");
    assert_eq!(
        deadline(Some("2026-12-14T10:00:00Z")),
        "2026-12-14T09:55:00Z"
    );
    assert_eq!(
        deadline(Some("2026-12-14T09:52:00Z")),
        "2026-12-14T09:52:00Z"
    );
    // Already started: the full five minutes.
    assert_eq!(
        deadline(Some("2026-12-14T09:45:00Z")),
        "2026-12-14T09:55:00Z"
    );
}

#[test]
fn a_deleted_occurrence_and_a_split_take_their_firings_with_them() {
    let mut f = fixture();
    let start = from_now(60);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:split@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=DAILY;COUNT=6\r\nSUMMARY:Split\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 30)),
    );
    record(&f, "/dav/calendars/me/work/split.ics", &raw);
    let at = |day: i64| minutes(start, day * 24 * 60 - 10);
    let identity = |day: i64| {
        Some(
            minutes(start, day * 24 * 60)
                .strftime("%Y%m%dT%H%M%SZ")
                .to_string(),
        )
    };
    let uids = |views: Vec<contract::ReminderView>| -> Vec<String> {
        views.into_iter().map(|view| view.uid).collect()
    };

    // This one: only that Occurrence's Reminder goes.
    contract::delete_event(
        &mut f.store,
        &id(f.cal, "split@tca", identity(2).as_deref()),
        Scope::ThisOne,
        "UTC",
    )
    .unwrap();
    assert!(around(&f, at(2), "UTC").is_empty());
    assert_eq!(uids(around(&f, at(1), "UTC")), ["split@tca"]);

    // This and following: the head keeps its firings, the old Series stops.
    contract::delete_event(
        &mut f.store,
        &id(f.cal, "split@tca", identity(4).as_deref()),
        Scope::ThisAndFollowing,
        "UTC",
    )
    .unwrap();
    assert_eq!(uids(around(&f, at(3), "UTC")), ["split@tca"]);
    assert!(!uids(around(&f, at(5), "UTC")).contains(&"split@tca".to_owned()));
}

#[test]
fn a_pending_edit_can_add_a_reminder_to_an_event_with_none() {
    let mut f = fixture();
    let start = from_now(120);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:added@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:No alarm yet\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 60)),
    );
    record(&f, "/dav/calendars/me/work/added.ics", &raw);
    assert!(around(&f, minutes(start, -15), "UTC").is_empty());

    // The resource is clean and has no alarm: only the newly queued change
    // makes it stale, through the stamp rather than the dirty index.
    contract::update_event(
        &mut f.store,
        &id(f.cal, "added@tca", None),
        &EventFields {
            reminders: Some(vec![15]),
            ..Default::default()
        },
        Scope::All,
        "UTC",
    )
    .unwrap();
    assert_eq!(around(&f, minutes(start, -15), "UTC").len(), 1);
}

#[test]
fn a_cancelled_override_produces_no_reminder() {
    let f = fixture();
    let start = from_now(120);
    let second = minutes(start, 24 * 60);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:cancelled-override@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Daily\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:cancelled-override@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:{}\r\nDTSTART:{}\r\nDTEND:{}\r\nSTATUS:CANCELLED\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 60)),
        ical_instant(second),
        ical_instant(second),
        ical_instant(minutes(second, 60)),
    );
    record(&f, "/dav/calendars/me/work/cancelled-override.ics", &raw);
    assert_eq!(around(&f, minutes(start, -10), "UTC").len(), 1);
    assert!(around(&f, minutes(second, -10), "UTC").is_empty());
}

#[test]
fn a_series_ended_by_until_invents_no_firings() {
    let f = fixture();
    let start = from_now(-5 * 24 * 60);
    let until = minutes(start, 2 * 24 * 60);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:until@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=DAILY;UNTIL={}\r\nSUMMARY:Until\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 30)),
        ical_instant(until),
    );
    record(&f, "/dav/calendars/me/work/until.ics", &raw);
    // The last Occurrence fires...
    assert_eq!(around(&f, minutes(until, -10), "UTC").len(), 1);
    // ...and the next would be a phantom.
    assert!(around(&f, minutes(start, 3 * 24 * 60 - 10), "UTC").is_empty());
}

#[test]
fn a_fired_reminder_is_not_delivered_again() {
    let f = fixture();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/fired.ics",
        &alarm_event("fired@tca", start, 10, ""),
    );
    let trigger = minutes(start, -10);
    assert_eq!(around(&f, trigger, "UTC").len(), 1);
    contract::mark_reminder_fired(
        &f.store,
        f.cal.raw(),
        "fired@tca",
        None,
        &due_instant(trigger),
        None,
    )
    .unwrap();
    assert!(around(&f, trigger, "UTC").is_empty());
}

#[test]
fn a_split_takes_the_old_series_later_firings_with_it() {
    let mut f = fixture();
    let start = from_now(60);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:split-series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=DAILY;COUNT=6\r\nSUMMARY:Series\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 30)),
    );
    record(&f, "/dav/calendars/me/work/split-series.ics", &raw);
    let at = |day: i64| minutes(start, day * 24 * 60 - 10);
    let identity = |day: i64| {
        Some(
            minutes(start, day * 24 * 60)
                .strftime("%Y%m%dT%H%M%SZ")
                .to_string(),
        )
    };
    let uids = |views: Vec<contract::ReminderView>| -> Vec<String> {
        views.into_iter().map(|view| view.uid).collect()
    };

    // An edit from one Occurrence on splits the Series in two.
    contract::update_event(
        &mut f.store,
        &id(f.cal, "split-series@tca", identity(3).as_deref()),
        &EventFields {
            title: Some("Renamed".into()),
            ..Default::default()
        },
        Scope::ThisAndFollowing,
        "UTC",
    )
    .unwrap();
    assert!(uids(around(&f, at(1), "UTC")).contains(&"split-series@tca".to_owned()));
    // From the split on, the old Series owns nothing.
    assert!(!uids(around(&f, at(4), "UTC")).contains(&"split-series@tca".to_owned()));
}

fn ics(body: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{body}END:VCALENDAR\r\n")
}

#[test]
fn import_ics_previews_a_floating_time_as_its_wall_clock() {
    let file = ics("BEGIN:VEVENT\r\n\
         UID:floating@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART:20261218T100000\r\n\
         DTEND:20261218T110000\r\n\
         SUMMARY:Floating\r\n\
         END:VEVENT\r\n");
    // Floating 10:00 is 10:00 everywhere: shown as written, not shifted
    // into the Display zone.
    let preview = json_of(contract::preview_ics_import(file.as_bytes(), "Europe/Berlin").unwrap());
    assert_eq!(preview["events"][0]["start"], "2026-12-18T10:00");
    assert_eq!(preview["events"][0]["end"], "2026-12-18T11:00");
}

#[test]
fn a_reminder_shown_in_the_last_day_stays_listed_until_acted_on() {
    let f = fixture();
    let start = from_now(120);
    let shared = copied_to_a_visible_calendar(&f, "shown@tca", start);
    let trigger = minutes(start, -10);
    let recent = |at: jiff::Timestamp| contract::recent_reminders(&f.store, at, "UTC").unwrap();
    assert!(recent(jiff::Timestamp::now()).is_empty());

    // Shown once for both copies: listed once, from the visible one, with
    // what its notification showed.
    let from = due_instant(minutes(trigger, -1));
    let to = due_instant(minutes(trigger, 1));
    let source = contract::ReminderSource::read(&f.store, &from, &to, "UTC").unwrap();
    let shown = source.due().unwrap();
    assert_eq!(shown.len(), 1);
    let _settled = source.settle(&f.store, &shown[0]).unwrap();
    let listed = recent(jiff::Timestamp::now());
    assert_eq!(listed, shown);

    // A day later it has aged out.
    assert!(recent(minutes(jiff::Timestamp::now(), 24 * 60 + 1)).is_empty());

    // Snoozed, it comes back as a notification instead; shown again, it is
    // listed again.
    contract::snooze_reminder(
        &f.store,
        shared.raw(),
        "shown@tca",
        None,
        &due_instant(trigger),
        &due_instant(minutes(trigger, 5)),
    )
    .unwrap();
    assert!(recent(jiff::Timestamp::now()).is_empty());
    for calendar in [f.cal, shared] {
        contract::mark_reminder_fired(
            &f.store,
            calendar.raw(),
            "shown@tca",
            None,
            &due_instant(trigger),
            Some(minutes(trigger, 5).as_second()),
        )
        .unwrap();
    }
    assert_eq!(recent(jiff::Timestamp::now()).len(), 1);

    // A disabled Calendar's copy no longer stands for it; the other does.
    f.store.set_calendar_disabled(shared, true).unwrap();
    let listed = recent(jiff::Timestamp::now());
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].calendar_id, f.cal.raw());
    f.store.set_calendar_disabled(f.cal, true).unwrap();
    assert!(recent(jiff::Timestamp::now()).is_empty());
    f.store.set_calendar_disabled(f.cal, false).unwrap();
    f.store.set_calendar_disabled(shared, false).unwrap();

    // Dismissed, it is done with.
    contract::dismiss_reminder(
        &f.store,
        shared.raw(),
        "shown@tca",
        None,
        &due_instant(trigger),
    )
    .unwrap();
    assert!(recent(jiff::Timestamp::now()).is_empty());
}

/// A daily Series of three with a 10-minute alarm, and `rest` appended
/// inside the calendar after the Primary (Overrides).
fn daily_series(uid: &str, start: jiff::Timestamp, primary: &str, rest: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Daily\r\n{primary}\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\n{rest}END:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 60)),
    )
}

/// Shows the Reminders due around `trigger`, as the planner does.
fn show_around(f: &Fixture, trigger: jiff::Timestamp) -> Vec<contract::ReminderView> {
    let source = contract::ReminderSource::read(
        &f.store,
        &due_instant(minutes(trigger, -1)),
        &due_instant(minutes(trigger, 1)),
        "UTC",
    )
    .unwrap();
    let shown = source.due().unwrap();
    for reminder in &shown {
        let _settled = source.settle(&f.store, reminder).unwrap();
    }
    shown
}

fn recent(f: &Fixture) -> Vec<contract::ReminderView> {
    contract::recent_reminders(&f.store, jiff::Timestamp::now(), "UTC").unwrap()
}

#[test]
fn a_utc_series_reminder_opens_its_occurrence() {
    // A notification opens its Occurrence by the Reminder's own identity,
    // which must be the one the week view names it by.
    let f = fixture();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/utc-series.ics",
        &daily_series("utc-series@tca", start, "", ""),
    );
    let second = minutes(start, 24 * 60);
    let shown = around(&f, minutes(second, -10), "UTC");
    assert_eq!(shown.len(), 1);
    let named = shown[0].recurrence_id.clone();
    assert_eq!(named.as_deref(), Some(ical_instant(second).as_str()));
    let opened = contract::get_occurrence(
        &f.store,
        &id(f.cal, "utc-series@tca", named.as_deref()),
        "UTC",
    );
    assert!(opened.is_ok(), "{opened:?}");
}

#[test]
fn a_reminder_years_ahead_of_its_occurrence_still_names_it() {
    let f = fixture();
    // Beyond the two years the Reminder rows look ahead for Occurrences.
    let lead = 800 * 24 * 60;
    let start = from_now(lead + 120);
    for (uid, rule) in [
        ("one-off@tca", ""),
        ("weekly-far@tca", "RRULE:FREQ=WEEKLY;COUNT=3\r\n"),
    ] {
        record(
            &f,
            &format!("/dav/calendars/me/work/{uid}.ics"),
            &alarm_event(uid, start, lead, rule),
        );
    }
    let mut shown = around(&f, minutes(start, -lead), "UTC");
    shown.sort_by(|a, b| a.uid.cmp(&b.uid));
    let named: Vec<_> = shown
        .iter()
        .map(|one| (one.uid.as_str(), one.start_at.clone()))
        .collect();
    assert_eq!(
        named,
        [
            ("one-off@tca", Some(due_instant(start))),
            ("weekly-far@tca", Some(due_instant(start))),
        ]
    );
}

#[test]
fn an_all_day_series_reminds_of_the_day_it_is_for() {
    let f = fixture();
    let day = from_now(3 * 24 * 60).as_second();
    let start = jiff::Timestamp::from_second(day - day.rem_euclid(86_400)).unwrap();
    let date = |at: jiff::Timestamp| at.strftime("%Y%m%d").to_string();
    let second = minutes(start, 24 * 60);
    record(
        &f,
        "/dav/calendars/me/work/all-day-series.ics",
        &format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:all-day-series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART;VALUE=DATE:{}\r\nDTEND;VALUE=DATE:{}\r\nSUMMARY:Offsite\r\n\
RRULE:FREQ=DAILY;COUNT=3\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT60M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            date(start),
            date(second),
        ),
    );
    let shown = around(&f, minutes(second, -60), "UTC");
    assert_eq!(shown.len(), 1);
    assert_eq!(
        shown[0].recurrence_id.as_deref(),
        Some(date(second).as_str())
    );
    assert_eq!(
        shown[0].start_at.as_deref(),
        Some(due_instant(second).as_str())
    );
}

#[test]
fn a_cancelled_series_reminds_only_through_an_override_of_its_own() {
    let f = fixture();
    let start = from_now(120);
    let second = minutes(start, 24 * 60);
    let third = minutes(second, 24 * 60);
    // The Primary is cancelled; the third Occurrence's Override is not.
    let raw = daily_series(
        "cancelled-series@tca",
        start,
        "STATUS:CANCELLED\r\n",
        &format!(
            "BEGIN:VEVENT\r\nUID:cancelled-series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:{}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Kept\r\nSTATUS:CONFIRMED\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\n",
            ical_instant(third),
            ical_instant(third),
            ical_instant(minutes(third, 60)),
        ),
    );
    record(&f, "/dav/calendars/me/work/cancelled-series.ics", &raw);
    assert!(around(&f, minutes(start, -10), "UTC").is_empty());
    assert!(around(&f, minutes(second, -10), "UTC").is_empty());
    assert_eq!(around(&f, minutes(third, -10), "UTC").len(), 1);
}

#[test]
fn a_timed_occurrence_at_midnight_keeps_its_override() {
    // A timed Occurrence at 00:00:00 is still a date-time: its Override
    // must match it, not be taken for an All-day date.
    let f = fixture();
    let day = from_now(3 * 24 * 60).as_second();
    let start = jiff::Timestamp::from_second(day - day.rem_euclid(86_400)).unwrap();
    let third = minutes(start, 2 * 24 * 60);
    let raw = daily_series(
        "midnight-series@tca",
        start,
        "STATUS:CANCELLED\r\n",
        &format!(
            "BEGIN:VEVENT\r\nUID:midnight-series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:{}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Kept\r\nSTATUS:CONFIRMED\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\n",
            ical_instant(third),
            ical_instant(third),
            ical_instant(minutes(third, 60)),
        ),
    );
    record(&f, "/dav/calendars/me/work/midnight-series.ics", &raw);
    assert!(around(&f, minutes(start, -10), "UTC").is_empty());
    let kept = around(&f, minutes(third, -10), "UTC");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].title, "Kept");
}

#[test]
fn a_recent_reminder_names_its_occurrence_and_goes_with_it() {
    let f = fixture();
    let start = from_now(-60 * 24 + 120);
    let second = minutes(start, 24 * 60);
    let href = "/dav/calendars/me/work/recent-series.ics";
    let moved = format!(
        "BEGIN:VEVENT\r\nUID:recent-series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:{}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Moved\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\n",
        ical_instant(second),
        ical_instant(second),
        ical_instant(minutes(second, 60)),
    );
    record(
        &f,
        href,
        &daily_series("recent-series@tca", start, "", &moved),
    );
    assert_eq!(show_around(&f, minutes(second, -10)).len(), 1);
    // The Override's title, as its notification showed it.
    let listed = recent(&f);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Moved");

    // That Occurrence deleted (an EXDATE, the Event still stored): gone.
    let excluded = daily_series(
        "recent-series@tca",
        start,
        &format!("EXDATE:{}\r\n", ical_instant(second)),
        "",
    );
    record(&f, href, &excluded);
    assert!(recent(&f).is_empty());

    // The whole Series cancelled: gone too.
    record(
        &f,
        href,
        &daily_series("recent-series@tca", start, "", &moved),
    );
    assert_eq!(recent(&f).len(), 1);
    record(
        &f,
        href,
        &daily_series("recent-series@tca", start, "STATUS:CANCELLED\r\n", ""),
    );
    assert!(recent(&f).is_empty());
}

#[test]
fn a_copy_restored_after_the_reminder_was_snoozed_does_not_list_it_again() {
    let mut f = fixture();
    let start = from_now(120);
    let shared = copied_to_a_visible_calendar(&f, "restored@tca", start);
    let trigger = minutes(start, -10);
    assert_eq!(show_around(&f, trigger).len(), 1);
    assert_eq!(recent(&f).len(), 1);

    // The hidden copy is deleted, the Reminder snoozed through the other,
    // and then the server gives the copy back.
    let href = "/dav/calendars/me/work/restored@tca.ics";
    f.store.tombstone(f.cal, href).unwrap();
    assert!(
        f.store
            .local_event(f.cal, "restored@tca")
            .unwrap()
            .is_none()
    );
    contract::snooze_reminder(
        &f.store,
        shared.raw(),
        "restored@tca",
        None,
        &due_instant(trigger),
        &due_instant(minutes(trigger, 5)),
    )
    .unwrap();
    record(&f, href, &alarm_event("restored@tca", start, 10, ""));
    assert!(recent(&f).is_empty());
}

#[test]
fn a_snooze_left_in_a_deleted_copy_does_not_hide_the_reminder_shown_again() {
    let mut f = fixture();
    // Started half an hour ago and still on, so its Snooze can fire again.
    let start = from_now(-30);
    let shared = copied_to_a_visible_calendar(&f, "again@tca", start);
    let trigger = minutes(start, -10);
    assert_eq!(show_around(&f, trigger).len(), 1);

    // Snoozed through the visible copy, which writes both copies' rows.
    let until = minutes(trigger, 5);
    contract::snooze_reminder(
        &f.store,
        shared.raw(),
        "again@tca",
        None,
        &due_instant(trigger),
        &due_instant(until),
    )
    .unwrap();
    assert!(recent(&f).is_empty());

    // The hidden copy is deleted when the Snooze fires again: only the
    // visible copy's row is recorded as shown, the other keeps its Snooze.
    let href = "/dav/calendars/me/work/again@tca.ics";
    f.store.tombstone(f.cal, href).unwrap();
    assert_eq!(show_around(&f, until).len(), 1);

    // The server gives the copy back: its Snooze is older than the
    // showing, so the Reminder stays listed.
    record(&f, href, &alarm_event("again@tca", start, 10, ""));
    assert_eq!(recent(&f).len(), 1);
}

// ---- Calendar Reminders for Read-only Calendars (#375) ----

/// A timed UTC Event with no alarm of its own.
fn plain_event(uid: &str, start: jiff::Timestamp, extra: &str) -> String {
    let end = minutes(start, 60);
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{uid}\r\n{extra}\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(end)
    )
}

/// Whether a plan holds a Reminder of `uid` at `at`.
fn plans(found: &[contract::ReminderView], uid: &str, at: jiff::Timestamp) -> bool {
    found
        .iter()
        .any(|one| one.uid == uid && one.trigger_at == due_instant(at))
}

#[test]
fn a_read_only_calendars_reminder_is_a_fallback_for_events_without_their_own() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(10), None, false).unwrap();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/plain.ics",
        &plain_event("plain@tca", start, ""),
    );
    record(
        &f,
        "/dav/calendars/me/work/own.ics",
        &alarm_event("own@tca", start, 30, ""),
    );

    // The Event without an alarm gets the Calendar's Reminder.
    assert!(plans(
        &around(&f, minutes(start, -10), "UTC"),
        "plain@tca",
        minutes(start, -10)
    ));
    // The one with its own keeps it, and gets no second one.
    let own = around(&f, minutes(start, -30), "UTC");
    assert!(plans(&own, "own@tca", minutes(start, -30)));
    assert!(!plans(
        &around(&f, minutes(start, -10), "UTC"),
        "own@tca",
        minutes(start, -10)
    ));
}

#[test]
fn silencing_a_read_only_calendars_source_drops_its_own_reminders_and_applies_the_calendars() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(10), None, true).unwrap();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/plain.ics",
        &plain_event("plain@tca", start, ""),
    );
    record(
        &f,
        "/dav/calendars/me/work/own.ics",
        &alarm_event("own@tca", start, 30, ""),
    );

    // Both fire the Calendar's Reminder; the source's 30-minute one is gone.
    let at_ten = around(&f, minutes(start, -10), "UTC");
    assert!(plans(&at_ten, "plain@tca", minutes(start, -10)));
    assert!(plans(&at_ten, "own@tca", minutes(start, -10)));
    assert!(around(&f, minutes(start, -30), "UTC").is_empty());

    // Silenced with no Calendar Reminder: nothing fires at all.
    contract::set_calendar_reminder(&f.store, f.cal.raw(), None, None, true).unwrap();
    assert!(around(&f, minutes(start, -10), "UTC").is_empty());
    assert!(around(&f, minutes(start, -30), "UTC").is_empty());
}

#[test]
fn a_read_only_calendars_all_day_reminder_counts_from_midnight() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), None, Some(-540), false).unwrap();
    let day = jiff::tz::TimeZone::UTC
        .to_datetime(jiff::Timestamp::now())
        .date()
        .tomorrow()
        .unwrap();
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:holiday@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART;VALUE=DATE:{}\r\nDTEND;VALUE=DATE:{}\r\nSUMMARY:Holiday\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        day.strftime("%Y%m%d"),
        day.tomorrow().unwrap().strftime("%Y%m%d"),
    );
    record(&f, "/dav/calendars/me/work/holiday.ics", &raw);
    let midnight = day
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    // -540 is on the day at 09:00.
    let nine = midnight + jiff::SignedDuration::from_mins(540);
    assert!(plans(&around(&f, nine, "UTC"), "holiday@tca", nine));
}

#[test]
fn a_hidden_read_only_calendar_still_reminds_but_a_disabled_one_stops() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(10), None, false).unwrap();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/plain.ics",
        &plain_event("plain@tca", start, ""),
    );
    let at = minutes(start, -10);
    assert!(plans(&around(&f, at, "UTC"), "plain@tca", at));

    contract::set_calendar_hidden(&f.store, f.cal.raw(), true).unwrap();
    assert!(plans(&around(&f, at, "UTC"), "plain@tca", at));

    contract::set_calendar_disabled(&f.store, f.cal.raw(), true).unwrap();
    assert!(around(&f, at, "UTC").is_empty());
}

#[test]
fn a_writable_calendar_has_no_calendar_reminder_and_a_read_only_flip_switches_it() {
    let f = fixture();
    let err =
        contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(10), None, false).unwrap_err();
    assert_eq!(err.kind, contract::ErrorKind::Validation);

    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/plain.ics",
        &plain_event("plain@tca", start, ""),
    );
    let at = minutes(start, -10);
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(10), None, false).unwrap();
    assert!(plans(&around(&f, at, "UTC"), "plain@tca", at));

    // Writable again: kept but inactive.
    f.store.set_calendar_read_only(f.cal, false).unwrap();
    assert!(around(&f, at, "UTC").is_empty());
    assert_eq!(
        contract::list_calendars(&f.store).unwrap()[0].calendar_reminder_timed,
        Some(10)
    );

    // Read-only again: back in effect.
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    assert!(plans(&around(&f, at, "UTC"), "plain@tca", at));
}

#[test]
fn a_calendar_reminder_is_range_checked() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    let span = 366 * 24 * 60;
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(span), Some(-span), false).unwrap();
    let err = contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(span + 1), None, false)
        .unwrap_err();
    assert_eq!(err.kind, contract::ErrorKind::Validation);
    let err = contract::set_calendar_reminder(&f.store, f.cal.raw(), None, Some(-span - 1), false)
        .unwrap_err();
    assert_eq!(err.kind, contract::ErrorKind::Validation);
    let err = contract::set_calendar_reminder(&f.store, 9999, Some(5), None, false).unwrap_err();
    assert_eq!(err.kind, contract::ErrorKind::NotFound);
}

#[test]
fn a_calendar_reminder_answers_past_the_projection_horizon_by_expansion() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(10), None, false).unwrap();
    let start = from_now(400 * 24 * 60);
    record(
        &f,
        "/dav/calendars/me/work/far.ics",
        &plain_event("far@tca", start, ""),
    );
    assert!(plans(
        &around(&f, minutes(start, -10), "UTC"),
        "far@tca",
        minutes(start, -10)
    ));
}

#[test]
fn occurrence_detail_lists_what_will_fire_and_marks_the_calendars_own() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(15), None, false).unwrap();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/plain.ics",
        &plain_event("plain@tca", start, ""),
    );
    let detail = contract::get_occurrence(&f.store, &id(f.cal, "plain@tca", None), "UTC").unwrap();
    assert_eq!(
        detail.reminder_plan,
        vec![contract::PlannedReminder {
            minutes: 15,
            from_calendar: true
        }]
    );

    // An Event with its own Reminder lists that one instead.
    record(
        &f,
        "/dav/calendars/me/work/own.ics",
        &alarm_event("own@tca", start, 30, ""),
    );
    let detail = contract::get_occurrence(&f.store, &id(f.cal, "own@tca", None), "UTC").unwrap();
    assert_eq!(
        detail.reminder_plan,
        vec![contract::PlannedReminder {
            minutes: 30,
            from_calendar: false
        }]
    );

    // Silenced: the source's 30 minutes is left out, the Calendar's shown.
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(15), None, true).unwrap();
    let detail = contract::get_occurrence(&f.store, &id(f.cal, "own@tca", None), "UTC").unwrap();
    assert_eq!(
        detail.reminder_plan,
        vec![contract::PlannedReminder {
            minutes: 15,
            from_calendar: true
        }]
    );
}

#[test]
fn a_calendar_reminder_projects_and_expands_alike() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(10), None, false).unwrap();
    // An unbounded daily Series with no alarm, running from long ago: the
    // same Event can be asked about inside the projection and past it.
    let start = from_now(-400 * 24 * 60);
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:daily@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=DAILY\r\nSUMMARY:Daily\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 30)),
    );
    record(&f, "/dav/calendars/me/work/daily.ics", &raw);

    // Near now the derived projection answers.
    let near = minutes(from_now(0), -10);
    assert!(plans(&around(&f, near, "UTC"), "daily@tca", near));
    // Past the horizon it falls back to expansion: the same firing.
    let far = minutes(from_now(400 * 24 * 60), -10);
    assert!(plans(&around(&f, far, "UTC"), "daily@tca", far));
}

#[test]
fn a_subscriptions_calendar_reminder_fires_for_its_events() {
    let mut f = fixture();
    let subscription = f
        .store
        .add_subscription(
            "https://example.org/holidays.ics",
            SubscriptionKind::Feed,
            "Holidays",
            None,
        )
        .unwrap()
        .unwrap();
    contract::set_calendar_reminder(&f.store, subscription.raw(), Some(10), None, false).unwrap();
    let start = from_now(120);
    f.store
        .record_server_copy(
            subscription,
            "/feed/holiday.ics",
            None,
            plain_event("holiday@tca", start, "").as_bytes(),
        )
        .unwrap();
    let at = minutes(start, -10);
    assert!(plans(&around(&f, at, "UTC"), "holiday@tca", at));
}

#[test]
fn the_window_roll_forward_re_projects_calendar_reminders() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(10), None, false).unwrap();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/plain.ics",
        &plain_event("plain@tca", start, ""),
    );
    let at = minutes(start, -10);
    // Builds the projection window around now.
    assert!(plans(&around(&f, at, "UTC"), "plain@tca", at));

    // Age the window past its horizon, as a long-running session would:
    // the next query must roll it forward and re-project this Calendar.
    let Fixture {
        _dir,
        store,
        cal,
        account,
    } = f;
    let path = _dir.path().join("tca.db");
    drop(store);
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE reminder_projection_state SET built_at = built_at - ?1 WHERE singleton = 1",
            [400 * 86_400],
        )
        .unwrap();
    }
    let f = Fixture {
        _dir,
        store: Store::open(&path).unwrap(),
        cal,
        account,
    };
    assert!(plans(&around(&f, at, "UTC"), "plain@tca", at));
}

#[test]
fn a_snooze_of_a_silenced_source_reminder_stays_quiet() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/own.ics",
        &alarm_event("own@tca", start, 30, ""),
    );
    let trigger = minutes(start, -30);
    let deadline = minutes(trigger, 5);
    contract::snooze_reminder(
        &f.store,
        f.cal.raw(),
        "own@tca",
        None,
        &due_instant(trigger),
        &due_instant(deadline),
    )
    .unwrap();
    // The Snooze is delivered at its deadline.
    assert!(
        around(&f, deadline, "UTC")
            .iter()
            .any(|one| one.uid == "own@tca")
    );

    // Silenced with no Calendar Reminder: the source's Reminder is gone, so
    // its pending Snooze must not notify again.
    contract::set_calendar_reminder(&f.store, f.cal.raw(), None, None, true).unwrap();
    assert!(
        !around(&f, deadline, "UTC")
            .iter()
            .any(|one| one.uid == "own@tca")
    );
}

#[test]
fn occurrence_detail_omits_reminders_that_cannot_fire() {
    let f = fixture();
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    contract::set_calendar_reminder(&f.store, f.cal.raw(), Some(15), None, false).unwrap();
    let start = from_now(120);
    record(
        &f,
        "/dav/calendars/me/work/cancelled.ics",
        &plain_event("cancelled@tca", start, "STATUS:CANCELLED\r\n"),
    );
    let detail =
        contract::get_occurrence(&f.store, &id(f.cal, "cancelled@tca", None), "UTC").unwrap();
    assert!(detail.reminder_plan.is_empty());

    // A declined Invitation does not remind either.
    let declined = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:declined@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Declined\r\n\
ORGANIZER:mailto:other@example.org\r\n\
ATTENDEE;PARTSTAT=DECLINED:mailto:me@example.org\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
        ical_instant(start),
        ical_instant(minutes(start, 60)),
    );
    record(&f, "/dav/calendars/me/work/declined.ics", &declined);
    let detail =
        contract::get_occurrence(&f.store, &id(f.cal, "declined@tca", None), "UTC").unwrap();
    assert!(detail.reminder_plan.is_empty());

    // The final dispatch check agrees: neither may surface after planning.
    let view = |uid: &str, at: jiff::Timestamp| contract::ReminderView {
        calendar_id: f.cal.raw(),
        uid: uid.into(),
        recurrence_id: None,
        trigger_at: due_instant(at),
        title: uid.into(),
        location: None,
        meeting_url: None,
        start_at: None,
        end_at: None,
    };
    assert!(
        !contract::reminder_still_planned(
            &f.store,
            &view("cancelled@tca", minutes(start, -15)),
            "UTC"
        )
        .unwrap()
    );
    assert!(
        !contract::reminder_still_planned(
            &f.store,
            &view("declined@tca", minutes(start, -10)),
            "UTC"
        )
        .unwrap()
    );
}

fn invited(address: &str) -> AttendeeInput {
    AttendeeInput {
        address: address.into(),
        name: None,
        role: AttendeeRole::Required,
    }
}

fn inviting(attendees: Vec<AttendeeInput>) -> EventFields {
    EventFields {
        attendees: Some(AttendeesEdit {
            before: vec![],
            after: attendees,
        }),
        ..EventFields::default()
    }
}

fn emails(detail: &Value) -> Vec<String> {
    detail["attendees"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["email"].as_str().unwrap().to_owned())
        .collect()
}

fn detail_of(f: &Fixture, id: &OccurrenceId) -> Value {
    json_of(contract::get_occurrence(&f.store, id, "UTC").unwrap())
}

#[test]
fn a_new_event_with_attendees_is_organized_by_the_primary_address() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    f.store
        .set_account_user_addresses(
            f.account,
            &[
                "mailto:first@example.org".into(),
                "mailto:me@example.org".into(),
            ],
        )
        .unwrap();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": f.cal.raw(), "title": "Kick-off",
        "start": "2026-12-16T09:00", "end": "2026-12-16T10:00",
        "attendees": [
            {"address": " mailto:one@example.org ", "name": "One", "role": "optional"},
            {"address": "ONE@example.org", "role": "required"},
            {"address": "two@example.org", "role": "chair"},
        ],
    }))
    .unwrap();
    let made = json_of(contract::create_event(&mut f.store, &new, "UTC").unwrap());
    let uid = made["upserted"][0]["id"]["uid"].as_str().unwrap();
    assert_eq!(made["upserted"][0]["readOnly"], false);
    let detail = detail_of(&f, &id(f.cal, uid, None));
    assert_eq!(
        detail["organizer"],
        json!({"email": "first@example.org", "name": null, "isMe": true})
    );
    assert_eq!(
        detail["attendees"],
        json!([
            {"email": "one@example.org", "name": "One", "role": "optional",
             "partstat": "needsAction", "delivery": null, "isMe": false},
            {"email": "two@example.org", "name": null, "role": "chair",
             "partstat": "needsAction", "delivery": null, "isMe": false},
        ])
    );
}

#[test]
fn an_attendee_list_queues_only_what_the_user_changed() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "me@example.org", "one@example.org");
    let mut edit = |after: Vec<AttendeeInput>| {
        let mut fields = inviting(after);
        fields.attendees.as_mut().unwrap().before = vec![invited("one@example.org")];
        contract::update_event(&mut f.store, &hosted, &fields, Scope::All, "UTC")
    };
    // The list as it stands is no edit.
    assert_eq!(
        edit(vec![invited("One@example.org")]).unwrap_err().kind,
        ErrorKind::Validation
    );
    edit(vec![invited("two@example.org")]).unwrap();
    assert_eq!(emails(&detail_of(&f, &hosted)), ["two@example.org"]);
    let queued = f.store.pending_changes().unwrap();
    assert_eq!(
        queued[0].intent["attendees"],
        json!([
            {"change": "remove", "address": "one@example.org"},
            {"change": "add", "address": "two@example.org", "name": null, "role": "required"},
        ])
    );
    // Sent only for this Event, and with its organizer, whatever the server
    // holds by then.
    assert_eq!(queued[0].intent["organizer"], "mailto:me@example.org");
    assert_eq!(queued[0].intent["event_uid"], hosted.uid.as_str());
}

#[test]
fn attendees_follow_the_edit_scope() {
    let occurrence =
        |f: &Fixture, day: &str| id(f.cal, "weekly@tca", Some(&format!("202612{day}T100000Z")));
    for (scope, others) in [(Scope::ThisOne, 0), (Scope::All, 1)] {
        let mut f = fixture();
        f.store.set_account_scheduling(f.account, true).unwrap();
        let one = occurrence(&f, "22");
        contract::update_event(
            &mut f.store,
            &one,
            &inviting(vec![invited("one@example.org")]),
            scope,
            "UTC",
        )
        .unwrap();
        assert_eq!(emails(&detail_of(&f, &one)), ["one@example.org"]);
        let other = detail_of(&f, &occurrence(&f, "15"));
        assert_eq!(emails(&other).len(), others, "{scope:?}");
        // A server refuses components that differ in their organizer.
        assert_eq!(other["organizer"]["isMe"], true);
    }
}

#[test]
fn inviting_needs_an_address_of_ones_own_and_a_plausible_guest() {
    let mut nameless = fixture_for_address("");
    nameless
        .store
        .set_account_scheduling(nameless.account, true)
        .unwrap();
    let standup = id(nameless.cal, "standup@tca", None);
    let err = contract::update_event(
        &mut nameless.store,
        &standup,
        &inviting(vec![invited("one@example.org")]),
        Scope::All,
        "UTC",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
    assert!(err.message.contains("email address"), "{}", err.message);

    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    for address in [
        "",
        "one",
        "@example.org",
        "one@",
        "a b@example.org",
        "a@b@c",
    ] {
        let err = contract::update_event(
            &mut f.store,
            &standup,
            &inviting(vec![invited(address)]),
            Scope::All,
            "UTC",
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{address:?}");
    }
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

#[test]
fn each_attendees_delivery_reads_from_the_resource() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "me@example.org", "one@example.org");
    for (status, delivery) in [
        ("1.0", json!("pending")),
        ("1.1", json!("sent")),
        ("\"1.1,5.1\"", json!("sent")),
        ("1.2", json!("delivered")),
        ("\"1.2\"", json!("delivered")),
        ("2.0", json!("delivered")),
        // An ignored parameter, and no code at all: no word on delivery.
        ("2.3", Value::Null),
        ("1.20", Value::Null),
        ("3.7", json!("failed")),
        ("5.1", json!("failed")),
    ] {
        let raw = f
            .store
            .server_copy(f.cal, "/dav/calendars/me/work/hosted.ics")
            .unwrap()
            .unwrap()
            .raw;
        let raw = String::from_utf8(raw).unwrap();
        let (head, tail) = raw.split_once("PARTSTAT=ACCEPTED").unwrap();
        let tail = tail.split_once(":mailto").unwrap().1;
        let raw = format!("{head}PARTSTAT=ACCEPTED;SCHEDULE-STATUS={status}:mailto{tail}");
        f.store
            .record_server_copy(
                f.cal,
                "/dav/calendars/me/work/hosted.ics",
                Some("\"2\""),
                raw.as_bytes(),
            )
            .unwrap();
        assert_eq!(
            detail_of(&f, &hosted)["attendees"][0]["delivery"],
            delivery,
            "{status}"
        );
    }
}

#[test]
fn only_a_failed_invitation_is_sent_again() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "me@example.org", "one@example.org");
    let href = "/dav/calendars/me/work/hosted.ics";
    let err =
        contract::retry_invitation(&mut f.store, &hosted, "one@example.org", "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    let raw = f.store.server_copy(f.cal, href).unwrap().unwrap().raw;
    let raw = String::from_utf8(raw).unwrap().replace(
        "PARTSTAT=ACCEPTED",
        "SCHEDULE-STATUS=\"5.1\";PARTSTAT=ACCEPTED",
    );
    f.store
        .record_server_copy(f.cal, href, Some("\"2\""), raw.as_bytes())
        .unwrap();
    let detail = detail_of(&f, &hosted);
    assert_eq!(detail["attendees"][0]["delivery"], "failed");
    assert_eq!(detail["occurrence"]["deliveryFailed"], true);
    contract::retry_invitation(&mut f.store, &hosted, "one@example.org", "UTC").unwrap();
    // On its way again, and not to be asked for twice.
    let detail = detail_of(&f, &hosted);
    assert_eq!(detail["attendees"][0]["delivery"], Value::Null);
    assert_eq!(detail["occurrence"]["pending"], true);
    contract::retry_invitation(&mut f.store, &hosted, "one@example.org", "UTC").unwrap_err();
}

#[test]
fn a_failed_delivery_between_others_is_not_the_users_concern() {
    let mut f = fixture();
    let shared = add_meeting(
        &mut f,
        "chair@example.org",
        "other@example.org\r\nATTENDEE;SCHEDULE-STATUS=5.1:mailto:third@example.org",
    );
    let detail = detail_of(&f, &shared);
    assert_eq!(emails(&detail), ["other@example.org", "third@example.org"]);
    assert_eq!(detail["occurrence"]["deliveryFailed"], false);
}

#[test]
fn a_server_without_scheduling_keeps_meetings_read_only_and_says_why() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "me@example.org", "one@example.org");
    f.store.set_account_scheduling(f.account, false).unwrap();
    let calendars = json_of(contract::list_calendars(&f.store).unwrap());
    assert_eq!(calendars[0]["schedules"], false);
    let detail = detail_of(&f, &hosted);
    assert_eq!(detail["occurrence"]["readOnly"], true);
    assert_eq!(detail["occurrence"]["unscheduled"], true);
    for err in [
        retitle(&mut f, &hosted).unwrap_err(),
        // Nor can an Event become a meeting there.
        contract::update_event(
            &mut f.store,
            &id(f.cal, "standup@tca", None),
            &inviting(vec![invited("one@example.org")]),
            Scope::All,
            "UTC",
        )
        .unwrap_err(),
    ] {
        assert_eq!(err.kind, ErrorKind::ReadOnly);
        assert!(err.message.contains("no CalDAV scheduling"), "{err:?}");
    }
    // Reminders are the user's own business.
    let reminders = EventFields {
        reminders: Some(vec![10]),
        ..EventFields::default()
    };
    contract::update_event(&mut f.store, &hosted, &reminders, Scope::All, "UTC").unwrap();
    // So is clearing their own Calendar.
    contract::delete_event(&mut f.store, &hosted, Scope::All, "UTC").unwrap();
    assert!(f.store.local_event(f.cal, "hosted@tca").unwrap().is_none());
}

#[test]
fn a_cancelled_invitation_reads_as_cancelled_and_takes_no_reply() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let cancelled = INVITE.replace("SUMMARY:", "STATUS:CANCELLED\r\nSUMMARY:");
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), cancelled.as_bytes())
        .unwrap();
    let invite = id(f.cal, "invite@tca", None);
    let detail = detail_of(&f, &invite);
    assert_eq!(detail["occurrence"]["cancelled"], true);
    assert_eq!(detail["replySupported"], false);
    for err in [
        contract::reply_event(
            &mut f.store,
            &invite,
            contract::Partstat::Accepted,
            Scope::All,
            "UTC",
        )
        .unwrap_err(),
        contract::retry_reply(&mut f.store, &invite, "UTC").unwrap_err(),
    ] {
        assert!(err.message.contains("cancelled"), "{err:?}");
    }
    // Clearing it from the Calendar stays possible.
    contract::delete_event(&mut f.store, &invite, Scope::All, "UTC").unwrap();
}

#[test]
fn a_reply_to_a_lone_override_answers_that_occurrence() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let raw = INVITE.replace(
        "UID:invite@tca\r\n",
        "UID:invite@tca\r\nRECURRENCE-ID;TZID=America/New_York:20261216T090000\r\n",
    );
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), raw.as_bytes())
        .unwrap();
    // The id the week shows it under.
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let shown = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["id"]["uid"] == "invite@tca")
        .unwrap();
    let one: OccurrenceId = serde_json::from_value(shown["id"].clone()).unwrap();
    assert!(one.recurrence_id.is_some(), "{shown}");
    contract::reply_event(
        &mut f.store,
        &one,
        contract::Partstat::Declined,
        Scope::All,
        "UTC",
    )
    .unwrap();
    let change = f.store.pending_changes().unwrap().remove(0);
    assert!(!change.target.recurrence_id.is_empty(), "{change:?}");
    assert_eq!(detail_of(&f, &one)["occurrence"]["declined"], true);
}

#[test]
fn a_change_the_server_refused_is_explained_on_its_event() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "me@example.org", "one@example.org");
    retitle(&mut f, &hosted).unwrap();
    assert_eq!(detail_of(&f, &hosted)["conflict"], Value::Null);
    let change = f.store.pending_changes().unwrap().remove(0);
    f.store
        .mark_conflict_at_revision(change.id, change.revision, pending::SCHEDULING_REFUSED)
        .unwrap();
    assert_eq!(
        detail_of(&f, &hosted)["conflict"],
        json!({"changeId": change.id.raw(), "reason": "scheduling-refused"})
    );
}

#[test]
fn attendees_added_from_one_occurrence_on_join_only_the_rest_of_the_series() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let from = id(f.cal, "weekly@tca", Some("20261222T100000Z"));
    let result = json_of(
        contract::update_event(
            &mut f.store,
            &from,
            &inviting(vec![invited("one@example.org")]),
            Scope::ThisAndFollowing,
            "UTC",
        )
        .unwrap(),
    );
    let tail = result["upserted"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["id"]["uid"] != "weekly@tca")
        .unwrap();
    let tail: OccurrenceId = serde_json::from_value(tail["id"].clone()).unwrap();
    let detail = detail_of(&f, &tail);
    assert_eq!(emails(&detail), ["one@example.org"]);
    assert_eq!(detail["organizer"]["isMe"], true);
    let before = detail_of(&f, &id(f.cal, "weekly@tca", Some("20261215T100000Z")));
    assert_eq!(emails(&before), Vec::<String>::new());
    assert_eq!(before["organizer"], Value::Null);
}

#[test]
fn an_attendee_edit_leaves_alone_who_the_user_did_not_see() {
    let mut f = fixture();
    // A room without an email address, and someone a sync brought in while
    // the popover still showed only the first two.
    let hosted = add_meeting(
        &mut f,
        "me@example.org",
        "ann@example.org\r\nATTENDEE;CUTYPE=ROOM:urn:uuid:room-1\r\n\
         ATTENDEE:mailto:carol@example.org",
    );
    let mut fields = inviting(vec![
        invited("ann@example.org"),
        invited("urn:uuid:room-1"),
        invited("bob@example.org"),
    ]);
    fields.attendees.as_mut().unwrap().before =
        vec![invited("ann@example.org"), invited("urn:uuid:room-1")];
    contract::update_event(&mut f.store, &hosted, &fields, Scope::All, "UTC").unwrap();
    assert_eq!(
        emails(&detail_of(&f, &hosted)),
        [
            "ann@example.org",
            "urn:uuid:room-1",
            "carol@example.org",
            "bob@example.org"
        ]
    );
}

#[test]
fn a_refused_move_is_explained_where_the_event_now_shows() {
    let mut f = fixture();
    let standup = id(f.cal, "standup@tca", None);
    let other = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/other/", "Other")
        .unwrap();
    let fields = EventFields {
        calendar_id: Some(other.raw()),
        ..EventFields::default()
    };
    contract::update_event(&mut f.store, &standup, &fields, Scope::All, "UTC").unwrap();
    let change = f.store.pending_changes().unwrap().remove(0);
    f.store
        .mark_conflict_at_revision(change.id, change.revision, pending::MOVE_TARGET_TAKEN)
        .unwrap();
    assert_eq!(
        detail_of(&f, &id(other, "standup@tca", None))["conflict"]["reason"],
        "move-target-taken"
    );
}

#[test]
fn an_attendees_name_cannot_carry_control_characters() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "me@example.org", "one@example.org");
    let named = |address: &str| AttendeeInput {
        name: Some("One\u{7}Two".into()),
        ..invited(address)
    };
    // Neither for someone added nor for someone renamed.
    for (before, after) in [
        (vec![], vec![named("two@example.org")]),
        (
            vec![invited("one@example.org")],
            vec![named("one@example.org")],
        ),
    ] {
        let fields = EventFields {
            attendees: Some(AttendeesEdit { before, after }),
            ..EventFields::default()
        };
        let err =
            contract::update_event(&mut f.store, &hosted, &fields, Scope::All, "UTC").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
        assert!(
            err.message.contains("control characters"),
            "{}",
            err.message
        );
    }
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

#[test]
fn inviting_to_one_occurrence_keeps_one_organizer_for_the_series() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let event = |start: &str, more: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:mixed@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:{start}\r\nDURATION:PT30M\r\n{more}\r\nSUMMARY:Mixed\r\nEND:VEVENT\r\n"
        )
    };
    let one = id(f.cal, "mixed@tca", Some("20261215T100000Z"));
    f.store
        .set_account_user_addresses(
            f.account,
            &[
                "mailto:me@example.org".into(),
                "mailto:alias@example.org".into(),
            ],
        )
        .unwrap();
    for (organizer, allowed) in [("alias@example.org", true), ("boss@example.org", false)] {
        let raw = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{}{}END:VCALENDAR\r\n",
            event(
                "20261214T100000Z",
                &format!("RRULE:FREQ=DAILY;COUNT=3\r\nORGANIZER:mailto:{organizer}"),
            ),
            event("20261215T110000Z", "RECURRENCE-ID:20261215T100000Z"),
        );
        f.store
            .record_server_copy(
                f.cal,
                "/dav/calendars/me/work/mixed.ics",
                Some("\"1\""),
                raw.as_bytes(),
            )
            .unwrap();
        let done = contract::update_event(
            &mut f.store,
            &one,
            &inviting(vec![invited("one@example.org")]),
            Scope::ThisOne,
            "UTC",
        );
        if !allowed {
            assert_eq!(done.unwrap_err().kind, ErrorKind::ReadOnly);
            assert_eq!(f.store.pending_changes().unwrap(), vec![]);
            continue;
        }
        done.unwrap();
        let local = f.store.local_event(f.cal, "mixed@tca").unwrap().unwrap();
        let organizers = local
            .event
            .people("20261215T100000Z")
            .organizer
            .into_iter()
            .chain(local.event.people("").organizer);
        assert!(
            organizers
                .map(|one| one.email().to_owned())
                .eq(["alias@example.org"; 2])
        );
        let change = f.store.pending_changes().unwrap().remove(0);
        pending::discard_change(&mut f.store, change.id).unwrap();
    }
}

#[test]
fn a_meeting_stays_in_its_calendar() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "me@example.org", "one@example.org");
    let standup = id(f.cal, "standup@tca", None);
    let other = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/other/", "Other")
        .unwrap();
    let moved = |attendees: Option<AttendeesEdit>| EventFields {
        calendar_id: Some(other.raw()),
        attendees,
        ..EventFields::default()
    };
    let invites = inviting(vec![invited("one@example.org")]).attendees;
    for (event, fields) in [(&hosted, moved(None)), (&standup, moved(invites))] {
        let err =
            contract::update_event(&mut f.store, event, &fields, Scope::All, "UTC").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
        assert!(err.message.contains("can't move"), "{}", err.message);
    }
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
    // Without attendees it moves as before.
    contract::update_event(&mut f.store, &standup, &moved(None), Scope::All, "UTC").unwrap();
}

#[test]
fn a_failed_invitation_to_one_occurrence_is_sent_again_for_that_one() {
    let mut f = fixture();
    let hosted = add_meeting(&mut f, "me@example.org", "one@example.org");
    let event = |start: &str, more: &str, status: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:hosted@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:{start}\r\nDURATION:PT30M\r\n{more}\r\nSUMMARY:Hosted\r\n\
             ORGANIZER:mailto:me@example.org\r\n\
             ATTENDEE{status}:mailto:one@example.org\r\nEND:VEVENT\r\n"
        )
    };
    let raw = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{}{}END:VCALENDAR\r\n",
        event("20261214T100000Z", "RRULE:FREQ=DAILY;COUNT=3", ""),
        event(
            "20261215T110000Z",
            "RECURRENCE-ID:20261215T100000Z",
            ";SCHEDULE-STATUS=5.1"
        ),
    );
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/hosted.ics",
            Some("\"2\""),
            raw.as_bytes(),
        )
        .unwrap();
    let one = OccurrenceId {
        recurrence_id: Some("20261215T100000Z".into()),
        ..hosted
    };
    contract::retry_invitation(&mut f.store, &one, "one@example.org", "UTC").unwrap();
    let change = f.store.pending_changes().unwrap().remove(0);
    let intent = tca_core::intent::Intent::from_stored(&change.kind, &change.intent).unwrap();
    assert_eq!(
        intent.resent_invitations(),
        Some(("20261215T100000Z", vec!["one@example.org"]))
    );
}

#[test]
fn a_cancelled_occurrence_does_not_block_retrying_the_series_reply() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let event =
        &INVITE[INVITE.find("BEGIN:VEVENT").unwrap()..INVITE.find("END:VCALENDAR").unwrap()];
    let day = "DTSTART;TZID=America/New_York:20261216T090000\r\n";
    assert!(event.contains(day));
    let cancelled = event.replace(
        "UID:invite@tca\r\n",
        "UID:invite@tca\r\nSTATUS:CANCELLED\r\n\
         RECURRENCE-ID;TZID=America/New_York:20261217T090000\r\n",
    );
    let raw = INVITE
        .replace(day, &format!("{day}RRULE:FREQ=DAILY;COUNT=3\r\n"))
        .replace("END:VCALENDAR", &format!("{cancelled}END:VCALENDAR"));
    f.store
        .record_server_copy(f.cal, INVITE_HREF, Some("\"2\""), raw.as_bytes())
        .unwrap();
    let series = id(f.cal, "invite@tca", None);
    contract::reply_event(
        &mut f.store,
        &series,
        contract::Partstat::Accepted,
        Scope::All,
        "UTC",
    )
    .unwrap();
    let one = id(f.cal, "invite@tca", Some("20261217T090000"));
    contract::retry_reply(&mut f.store, &one, "UTC").unwrap();
    let changes = f.store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].target.recurrence_id, "");
}

#[test]
fn a_cancelled_meeting_sends_no_failed_invitation_again() {
    let mut f = fixture();
    f.store.set_account_scheduling(f.account, true).unwrap();
    let hosted = add_meeting(&mut f, "me@example.org", "one@example.org");
    let href = "/dav/calendars/me/work/hosted.ics";
    let raw = f.store.server_copy(f.cal, href).unwrap().unwrap().raw;
    let raw = String::from_utf8(raw)
        .unwrap()
        .replace("PARTSTAT=ACCEPTED", "PARTSTAT=ACCEPTED;SCHEDULE-STATUS=5.1")
        .replace("SUMMARY:", "STATUS:CANCELLED\r\nSUMMARY:");
    f.store
        .record_server_copy(f.cal, href, Some("\"2\""), raw.as_bytes())
        .unwrap();
    let err =
        contract::retry_invitation(&mut f.store, &hosted, "one@example.org", "UTC").unwrap_err();
    assert!(err.message.contains("cancelled"), "{err:?}");
    assert_eq!(f.store.pending_changes().unwrap(), vec![]);
}

/// An Event resource of its own UID: `lines` are the VEVENT's from DTSTART on.
fn people_event(uid: &str, lines: &[&str]) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
         BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n{}\r\n\
         END:VEVENT\r\nEND:VCALENDAR\r\n",
        lines.join("\r\n")
    )
}

/// A Calendar with no Events yet, beside the fixture's own.
fn empty_calendar(f: &Fixture, name: &str) -> CalendarId {
    f.store
        .add_calendar(f.account, &format!("/dav/calendars/me/{name}/"), name)
        .unwrap()
}

fn store_people(f: &Fixture, cal: CalendarId, uid: &str, lines: &[&str]) {
    f.store
        .record_server_copy(
            cal,
            &format!("/dav/{}/{uid}.ics", cal.raw()),
            None,
            people_event(uid, lines).as_bytes(),
        )
        .unwrap();
}

const SUGGEST_NOW: &str = "2026-12-14T12:00:00Z";

fn suggested(f: &Fixture, cal: CalendarId) -> serde_json::Value {
    json_of(contract::list_attendee_suggestions(&f.store, cal.raw(), SUGGEST_NOW).unwrap())
}

#[test]
fn attendee_suggestions_name_organizers_and_attendees_most_recent_first() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    assert_eq!(suggested(&f, cal), json!([]));
    store_people(
        &f,
        cal,
        "old",
        &[
            "DTSTART:20260301T100000Z",
            "DTEND:20260301T110000Z",
            "ORGANIZER;CN=Olga Boss:mailto:olga@example.org",
            "ATTENDEE:mailto:zed@example.org",
            "ATTENDEE;CN=me:MAILTO:ME@example.org",
        ],
    );
    // Learned as it is stored, after the first read.
    store_people(
        &f,
        cal,
        "newer",
        &[
            "DTSTART:20260601T100000Z",
            "DTEND:20260601T110000Z",
            "ATTENDEE;CN=Ann Lee:mailto:ann@example.org",
        ],
    );
    assert_eq!(
        suggested(&f, cal),
        json!([
            { "email": "ann@example.org", "name": "Ann Lee" },
            { "email": "olga@example.org", "name": "Olga Boss" },
            { "email": "zed@example.org", "name": null },
        ])
    );
}

#[test]
fn attendee_suggestions_stay_within_their_calendar() {
    let mut f = fixture();
    let cal = empty_calendar(&f, "people");
    let sibling = empty_calendar(&f, "sibling");
    let other_account = f
        .store
        .add_account(&NewAccount {
            base_url: "https://other.example.org/".into(),
            username: "me".into(),
            email_address: "other-me@example.org".into(),
        })
        .unwrap();
    let foreign = f
        .store
        .add_calendar(other_account, "/other/", "Other")
        .unwrap();
    for (cal, who) in [(cal, "ann"), (sibling, "bob"), (foreign, "cat")] {
        let attendee = format!("ATTENDEE:mailto:{who}@example.org");
        store_people(&f, cal, who, &["DTSTART:20260301T100000Z", &attendee]);
    }
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "ann@example.org", "name": null }])
    );
    // Unknown and removed Calendars answer an empty list, not an error.
    assert_eq!(
        json_of(contract::list_attendee_suggestions(&f.store, 9999, SUGGEST_NOW).unwrap()),
        json!([])
    );
    f.store.remove_account(f.account).unwrap();
    assert_eq!(suggested(&f, cal), json!([]));
    assert_eq!(
        suggested(&f, foreign),
        json!([{ "email": "cat@example.org", "name": null }])
    );
    let err = contract::list_attendee_suggestions(&f.store, foreign.raw(), "soon").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn attendee_suggestions_leave_out_events_still_to_come() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    store_people(
        &f,
        cal,
        "future",
        &[
            "DTSTART:20270301T100000Z",
            "DTEND:20270301T110000Z",
            "ATTENDEE:mailto:future@example.org",
        ],
    );
    // A DURATION or an Override leaves the search span without a bound; the
    // Event is in the future all the same.
    store_people(
        &f,
        cal,
        "lasting",
        &[
            "DTSTART:20270301T100000Z",
            "DURATION:PT1H",
            "ATTENDEE:mailto:lasting@example.org",
        ],
    );
    store_people(
        &f,
        cal,
        "overridden",
        &[
            "DTSTART:20270301T100000Z",
            "RRULE:FREQ=DAILY",
            "ATTENDEE:mailto:series@example.org",
            "END:VEVENT",
            "BEGIN:VEVENT",
            "UID:overridden",
            "DTSTAMP:20261201T000000Z",
            "RECURRENCE-ID:20270302T100000Z",
            "DTSTART:20270302T120000Z",
            "ATTENDEE:mailto:guest@example.org",
        ],
    );
    assert_eq!(suggested(&f, cal), json!([]));
    // Time passing is enough: nothing is written in between.
    let later = json_of(
        contract::list_attendee_suggestions(&f.store, cal.raw(), "2027-04-01T00:00:00Z").unwrap(),
    );
    assert_eq!(later.as_array().unwrap().len(), 4);

    store_people(
        &f,
        cal,
        "ongoing",
        &[
            "DTSTART:20261214T110000Z",
            "DTEND:20261214T130000Z",
            "ATTENDEE:mailto:ongoing@example.org",
        ],
    );
    store_people(
        &f,
        cal,
        "weekly",
        &[
            "DTSTART:20260105T100000Z",
            "DTEND:20260105T110000Z",
            "RRULE:FREQ=WEEKLY",
            "ATTENDEE:mailto:weekly@example.org",
        ],
    );
    assert_eq!(
        suggested(&f, cal),
        json!([
            { "email": "ongoing@example.org", "name": null },
            { "email": "weekly@example.org", "name": null },
        ])
    );
}

#[test]
fn attendee_suggestions_keep_one_row_per_address_with_its_latest_name() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    let met = |uid: &str, start: &str, attendee: &str| {
        store_people(&f, cal, uid, &[&format!("DTSTART:{start}"), attendee]);
    };
    met(
        "b",
        "20260601T100000Z",
        "ATTENDEE;CN=Ann Married:mailto:Ann@example.org",
    );
    // Neither an older Event stored later nor a nameless newer one renames.
    met(
        "a",
        "20260101T100000Z",
        "ATTENDEE;CN=Ann Maiden:mailto:ann@EXAMPLE.org",
    );
    met("c", "20260701T100000Z", "ATTENDEE:mailto:ann@example.org");
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "Ann@example.org", "name": "Ann Married" }])
    );
    // The same Event stored again with a corrected name does.
    met(
        "b",
        "20260601T100000Z",
        "ATTENDEE;CN=Ann Corrected:mailto:ann@example.org",
    );
    assert_eq!(suggested(&f, cal)[0]["name"], json!("Ann Corrected"));
}

#[test]
fn attendee_suggestions_offer_only_addresses_the_form_accepts() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    store_people(
        &f,
        cal,
        "odd",
        &[
            "DTSTART:20260301T100000Z",
            "ATTENDEE;CN=Room:urn:uuid:1234",
            "ATTENDEE;CN=Blank:mailto:",
            "ATTENDEE;CN=Two:mailto:a@b@c",
            "ATTENDEE;CN=Bad\u{7}Name:mailto:bell@example.org",
        ],
    );
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "bell@example.org", "name": null }])
    );
}

#[test]
fn a_locally_created_event_teaches_its_attendees() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    f.store
        .record_local_copy(
            cal,
            "/dav/calendars/me/people/new.ics",
            people_event(
                "new",
                &[
                    "DTSTART:20260301T100000Z",
                    "ATTENDEE:mailto:ann@example.org",
                ],
            )
            .as_bytes(),
        )
        .unwrap();
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "ann@example.org", "name": null }])
    );
}

#[test]
fn a_planned_event_neither_renames_nor_reorders_people_already_met() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    for (uid, start, attendee) in [
        (
            "met-ann",
            "20260110T100000Z",
            "ATTENDEE;CN=Ann Lee:mailto:ann@example.org",
        ),
        (
            "met-bob",
            "20261201T100000Z",
            "ATTENDEE;CN=Bob:mailto:bob@example.org",
        ),
        (
            "plan",
            "20270301T100000Z",
            "ATTENDEE;CN=A.:mailto:ann@example.org",
        ),
    ] {
        store_people(&f, cal, uid, &[&format!("DTSTART:{start}"), attendee]);
    }
    assert_eq!(
        suggested(&f, cal),
        json!([
            { "email": "bob@example.org", "name": "Bob" },
            { "email": "ann@example.org", "name": "Ann Lee" },
        ])
    );
    // Once the planned Event has started, it counts like any other.
    assert_eq!(
        json_of(
            contract::list_attendee_suggestions(&f.store, cal.raw(), "2027-04-01T00:00:00Z")
                .unwrap()
        ),
        json!([
            { "email": "ann@example.org", "name": "A." },
            { "email": "bob@example.org", "name": "Bob" },
        ])
    );
}

#[test]
fn a_garbled_name_is_never_suggested() {
    let f = fixture();
    let cal = empty_calendar(&f, "garbled");
    for (uid, start, attendee) in [
        (
            "intact",
            "20261101T100000Z",
            "ATTENDEE;CN=Ann Göbel:mailto:ann@example.org",
        ),
        // The two halves of an umlaut, each decoded on its own.
        (
            "garbled-ann",
            "20261201T100000Z",
            "ATTENDEE;CN=Ann G\u{FFFD}\u{FFFD}bel:mailto:ann@example.org",
        ),
        (
            "garbled-bob",
            "20261102T100000Z",
            "ATTENDEE;CN=Bob G\u{FFFD}\u{FFFD}bel:mailto:bob@example.org",
        ),
    ] {
        store_people(&f, cal, uid, &[&format!("DTSTART:{start}"), attendee]);
    }
    assert_eq!(
        suggested(&f, cal),
        json!([
            // The name an intact Event gave stays.
            { "email": "ann@example.org", "name": "Ann Göbel" },
            { "email": "bob@example.org", "name": null },
        ])
    );
}

/// Every learned contact of `cal`, as Settings lists it.
fn contacts_of(f: &Fixture, cal: CalendarId) -> Vec<contract::LearnedContactView> {
    let mut found = contract::list_learned_contacts(&f.store).unwrap();
    found.retain(|contact| contact.calendar_id == cal.raw());
    found
}

fn edit_contact(
    f: &Fixture,
    cal: CalendarId,
    email: &str,
    new_email: &str,
    name: Option<&str>,
) -> Result<contract::LearnedContactView, contract::ApiError> {
    contract::edit_learned_contact(&f.store, cal.raw(), email, new_email, name)
}

/// Stores an Event of `cal` with one attendee, met in June 2026.
fn meet(f: &Fixture, cal: CalendarId, uid: &str, attendee: &str) {
    store_people(f, cal, uid, &["DTSTART:20260601T100000Z", attendee]);
}

const ANN: &str = "ATTENDEE;CN=Ann Lee:mailto:ann@example.org";
const BOB: &str = "ATTENDEE;CN=Bob:mailto:bob@example.org";

#[test]
fn learned_contacts_are_listed_per_calendar_and_address() {
    let f = fixture();
    let work = empty_calendar(&f, "people");
    let home = empty_calendar(&f, "home");
    f.store
        .set_calendar_display_name(home, Some("Family"))
        .unwrap();
    f.store.set_calendar_read_only(home, true).unwrap();
    f.store.set_calendar_hidden(home, true).unwrap();
    f.store.set_calendar_disabled(home, true).unwrap();
    meet(&f, work, "bob", BOB);
    meet(&f, work, "ann", ANN);
    meet(&f, home, "ann", ANN);
    // Only an Event still to come names Eve.
    let eve = "ATTENDEE;CN=Eve:mailto:eve@example.org";
    store_people(&f, work, "plan", &["DTSTART:29990101T100000Z", eve]);
    assert_eq!(
        json_of(contacts_of(&f, work)),
        json!([
            { "calendarId": work.raw(), "calendarName": "people",
              "email": "ann@example.org", "name": "Ann Lee", "edited": false },
            { "calendarId": work.raw(), "calendarName": "people",
              "email": "bob@example.org", "name": "Bob", "edited": false },
            { "calendarId": work.raw(), "calendarName": "people",
              "email": "eve@example.org", "name": "Eve", "edited": false },
        ])
    );
    edit_contact(&f, home, "ann@example.org", "ann@example.org", Some("Sis")).unwrap();
    assert_eq!(
        json_of(contacts_of(&f, home)),
        json!([{ "calendarId": home.raw(), "calendarName": "Family",
                 "email": "ann@example.org", "name": "Sis", "edited": true }])
    );
    assert_eq!(contacts_of(&f, work)[0].name.as_deref(), Some("Ann Lee"));
}

#[test]
fn an_edited_contact_is_suggested_by_its_new_name_and_address() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    meet(&f, cal, "ann", ANN);
    let saved = edit_contact(
        &f,
        cal,
        "ANN@example.org",
        " mailto:Ann.New@example.org ",
        Some("  Ann New "),
    )
    .unwrap();
    assert_eq!(
        json_of(saved),
        json!({ "calendarId": cal.raw(), "calendarName": "people",
                "email": "Ann.New@example.org", "name": "Ann New", "edited": true })
    );
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "Ann.New@example.org", "name": "Ann New" }])
    );
    // Found by the address it was learned with too; a blank name clears it.
    edit_contact(&f, cal, "ann@example.org", "ann@example.org", Some("  ")).unwrap();
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "ann@example.org", "name": null }])
    );
    assert_eq!(contacts_of(&f, cal).len(), 1);
}

#[test]
fn an_edit_that_would_break_a_contact_is_refused() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    meet(&f, cal, "ann", ANN);
    meet(&f, cal, "bob", BOB);
    let before = contacts_of(&f, cal);
    let ann = "ann@example.org";
    for (email, name) in [
        (ann, Some("ANN@example.org")),
        (ann, Some("Ann\u{7}Lee")),
        (ann, Some("Ann G\u{FFFD}bel")),
        ("", Some("Ann")),
        ("ann", Some("Ann")),
        ("ann lee@example.org", None),
        // Bob's, whatever its case.
        ("BOB@example.org", Some("Ann")),
    ] {
        let err = edit_contact(&f, cal, ann, email, name).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{email:?} {name:?}");
    }
    let err = edit_contact(&f, cal, "eve@example.org", ann, None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    let err = contract::edit_learned_contact(&f.store, 9999, ann, ann, None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert_eq!(contacts_of(&f, cal), before);

    // An address another contact was edited to is taken as well, and the
    // one it left is free again.
    edit_contact(&f, cal, "bob@example.org", "rob@example.org", None).unwrap();
    let err = edit_contact(&f, cal, ann, "Rob@example.org", None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    edit_contact(&f, cal, ann, "bob@example.org", Some("Ann")).unwrap();
    // The address shown wins over the one learned: this is Ann.
    let shown = edit_contact(&f, cal, "bob@example.org", "bob@example.org", Some("Annie"));
    assert_eq!(shown.unwrap().name.as_deref(), Some("Annie"));
    assert_eq!(
        suggested(&f, cal),
        json!([
            { "email": "bob@example.org", "name": "Annie" },
            { "email": "rob@example.org", "name": null },
        ])
    );
}

#[test]
fn events_never_change_an_edited_contact() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    meet(&f, cal, "ann", ANN);
    store_people(&f, cal, "bob", &["DTSTART:20260701T100000Z", BOB]);
    edit_contact(&f, cal, "ann@example.org", "new@example.org", Some("Ann")).unwrap();
    // The Event she was met at, stored again with another name.
    meet(&f, cal, "ann", "ATTENDEE;CN=A. Lee:mailto:ann@example.org");
    store_people(
        &f,
        cal,
        "later",
        &[
            "DTSTART:20261201T100000Z",
            "ATTENDEE;CN=Old:mailto:Ann@example.org",
            "ATTENDEE;CN=New:mailto:NEW@example.org",
            "ATTENDEE;CN=Cat:mailto:cat@example.org",
        ],
    );
    assert_eq!(
        suggested(&f, cal),
        json!([
            { "email": "cat@example.org", "name": "Cat" },
            { "email": "bob@example.org", "name": "Bob" },
            { "email": "new@example.org", "name": "Ann" },
        ])
    );
    assert_eq!(contacts_of(&f, cal).len(), 3);
}

#[test]
fn inviting_an_edited_contact_neither_changes_nor_moves_it() {
    let mut f = fixture();
    let cal = calendar_with_ann_and_bob(&f);
    edit_contact(&f, cal, "ann@example.org", "new@example.org", Some("Ann")).unwrap();
    let named = |address: &str| AttendeeInput {
        name: Some("Someone".into()),
        ..invited(address)
    };
    contract::update_event(
        &mut f.store,
        &id(cal, "mine", None),
        &inviting(vec![named("ann@example.org"), named("new@example.org")]),
        Scope::All,
        "UTC",
    )
    .unwrap();
    assert_eq!(
        suggested_now(&f, cal),
        ["bob@example.org", "new@example.org"]
    );
    let listed = contacts_of(&f, cal);
    let names: Vec<_> = listed.iter().map(|one| one.name.as_deref()).collect();
    assert_eq!(names, [Some("Ann"), Some("Bob")]);
}

#[test]
fn an_edited_contact_of_a_planned_event_waits_for_its_start() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    store_people(&f, cal, "plan", &["DTSTART:20270301T100000Z", ANN]);
    edit_contact(&f, cal, "ann@example.org", "new@example.org", Some("Ann")).unwrap();
    assert_eq!(suggested(&f, cal), json!([]));
    let later = contract::list_attendee_suggestions(&f.store, cal.raw(), "2027-04-01T00:00:00Z");
    assert_eq!(
        json_of(later.unwrap()),
        json!([{ "email": "new@example.org", "name": "Ann" }])
    );
}

#[test]
fn inviting_an_edited_contact_of_a_planned_event_suggests_it_at_once() {
    // By the address it is shown with, or by the one it was learned with.
    for invited_as in ["NEW@example.org", "eve@example.org"] {
        let mut f = fixture();
        let cal = calendar_with_ann_and_bob(&f);
        let eve = "ATTENDEE;CN=Eve:mailto:eve@example.org";
        let evie = "ATTENDEE;CN=Evie:mailto:eve@example.org";
        store_people(&f, cal, "plan", &["DTSTART:29990101T100000Z", eve]);
        store_people(&f, cal, "plan-2", &["DTSTART:29990201T100000Z", evie]);
        edit_contact(&f, cal, "eve@example.org", "new@example.org", Some("Eva")).unwrap();
        assert_eq!(
            suggested_now(&f, cal),
            ["bob@example.org", "ann@example.org"]
        );
        let someone = AttendeeInput {
            name: Some("Someone".into()),
            ..invited(invited_as)
        };
        contract::update_event(
            &mut f.store,
            &id(cal, "mine", None),
            &inviting(vec![someone]),
            Scope::All,
            "UTC",
        )
        .unwrap();
        assert_eq!(
            suggested_now(&f, cal),
            ["new@example.org", "bob@example.org", "ann@example.org"],
            "invited as {invited_as}"
        );
        let listed = contacts_of(&f, cal);
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[2].name.as_deref(), Some("Eva"));
    }
}

#[test]
fn a_contact_cannot_be_edited_to_an_address_of_the_users_own() {
    let f = fixture();
    set_alias_addresses(&f.store, f.account, &["alias@example.org".into()]).unwrap();
    let cal = empty_calendar(&f, "people");
    meet(&f, cal, "ann", ANN);
    let (listed, offered) = (contacts_of(&f, cal), suggested(&f, cal));
    for own in ["ME@example.org", " alias@Example.org "] {
        let err = edit_contact(&f, cal, "ann@example.org", own, Some("Ann")).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{own:?}");
        assert!(err.message.contains(own.trim()), "{}", err.message);
        assert_eq!(contacts_of(&f, cal), listed);
        assert_eq!(suggested(&f, cal), offered);
    }
}

/// The addresses of `cal`'s learned contacts, as Settings lists them.
fn listed(f: &Fixture, cal: CalendarId) -> Vec<String> {
    let found = contacts_of(f, cal).into_iter();
    found.map(|contact| contact.email).collect()
}

#[test]
fn the_users_own_addresses_are_never_learned() {
    // Without a server address set the Account's email address is the user's;
    // with one, only what it lists.
    for (server, own, others) in [
        (vec![], vec!["me"], vec!["work", "home"]),
        (
            vec!["mailto:Work@Example.org", " MAILTO:home@example.org "],
            vec!["work", "home"],
            vec!["me"],
        ),
    ] {
        let f = fixture();
        let server: Vec<String> = server.into_iter().map(str::to_owned).collect();
        f.store
            .set_account_user_addresses(f.account, &server)
            .unwrap();
        set_alias_addresses(&f.store, f.account, &["alias@example.org".into()]).unwrap();
        let cal = empty_calendar(&f, "people");
        let organizer = format!("ORGANIZER;CN=Myself:MAILTO:{}@Example.ORG", own[0]);
        let mut lines = vec!["DTSTART:20260601T100000Z".to_owned(), organizer];
        for who in own.iter().chain(&["alias"]).chain(&others) {
            lines.push(format!(
                "ATTENDEE:mailto:{}@example.org",
                who.to_uppercase()
            ));
        }
        lines.push(ANN.to_owned());
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        store_people(&f, cal, "all", &lines);
        // Nor does storing it again teach them.
        store_people(&f, cal, "all", &lines);

        let mut expected: Vec<String> = others
            .iter()
            .map(|who| format!("{}@example.org", who.to_uppercase()))
            .chain(["ann@example.org".to_owned()])
            .collect();
        expected.sort_by_key(|address| address.to_lowercase());
        let mut found = listed(&f, cal);
        found.sort_by_key(|address| address.to_lowercase());
        assert_eq!(found, expected);
        let mut offered = suggested_now(&f, cal);
        offered.sort_by_key(|address| address.to_lowercase());
        assert_eq!(offered, expected);
    }
}

#[test]
fn leaving_the_user_out_keeps_the_names_and_order_of_the_others() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    let me = "ORGANIZER;CN=Myself:MAILTO:ME@example.org";
    store_people(&f, cal, "old", &["DTSTART:20260601T100000Z", me, ANN]);
    // Only the Override names the user as an attendee, and Bob.
    let raw = people_event(
        "new",
        &["DTSTART:20260701T100000Z", "RRULE:FREQ=DAILY;COUNT=3"],
    );
    let changed = format!(
        "BEGIN:VEVENT\r\nUID:new\r\nDTSTAMP:20260101T000000Z\r\n\
         RECURRENCE-ID:20260702T100000Z\r\nDTSTART:20260702T110000Z\r\n\
         ATTENDEE;CN=Myself:mailto:me@Example.org\r\n{BOB}\r\nEND:VEVENT\r\nEND:VCALENDAR"
    );
    let raw = raw.replace("END:VCALENDAR", &changed);
    f.store
        .record_server_copy(cal, "/dav/new.ics", None, raw.as_bytes())
        .unwrap();
    assert_eq!(
        suggested(&f, cal),
        json!([
            { "email": "bob@example.org", "name": "Bob" },
            { "email": "ann@example.org", "name": "Ann Lee" },
        ])
    );
    assert_eq!(listed(&f, cal), ["ann@example.org", "bob@example.org"]);
}

#[test]
fn a_new_alias_leaves_the_learned_contacts_of_every_calendar_for_good() {
    let mut f = fixture();
    let cal = empty_calendar(&f, "people");
    let closed = empty_calendar(&f, "closed");
    for cal in [cal, closed] {
        meet(&f, cal, "ann", ANN);
        meet(&f, cal, "bob", BOB);
    }
    f.store.set_calendar_read_only(closed, true).unwrap();
    f.store.set_calendar_hidden(closed, true).unwrap();
    f.store.set_calendar_disabled(closed, true).unwrap();
    let other = f
        .store
        .add_account(&NewAccount {
            base_url: "https://dav.example.com/".into(),
            username: "other".into(),
            email_address: "other@example.com".into(),
        })
        .unwrap();
    let others = f.store.add_calendar(other, "/other/", "Other").unwrap();
    let feed = f
        .store
        .add_subscription(
            "https://feeds.example.org/team.ics",
            tca_core::store::SubscriptionKind::Feed,
            "Team",
            None,
        )
        .unwrap()
        .unwrap();

    set_alias_addresses(&f.store, f.account, &["BOB@example.org".into()]).unwrap();
    // Another Account's address is a person like any other, and a
    // Subscription has no user.
    let me = "ATTENDEE:mailto:me@example.org";
    for cal in [others, feed] {
        store_people(&f, cal, "all", &["DTSTART:20260601T100000Z", BOB, me]);
        assert_eq!(listed(&f, cal), ["bob@example.org", "me@example.org"]);
        assert_eq!(suggested_now(&f, cal).len(), 2);
    }
    // Taking the alias away teaches nothing from the Events stored.
    for aliases in [vec!["BOB@example.org".to_owned()], vec![]] {
        set_alias_addresses(&f.store, f.account, &aliases).unwrap();
        for cal in [cal, closed] {
            assert_eq!(listed(&f, cal), ["ann@example.org"]);
            assert_eq!(suggested_now(&f, cal), ["ann@example.org"]);
        }
    }
}

#[test]
fn an_address_no_longer_the_users_is_learned_from_new_events_only() {
    let bob = || vec!["bob@example.org".to_owned()];
    type Save = fn(&Fixture, Vec<String>);
    let saves: [Save; 2] = [
        |f, own| set_alias_addresses(&f.store, f.account, &own).unwrap(),
        |f, own| f.store.set_account_user_addresses(f.account, &own).unwrap(),
    ];
    for save in saves {
        let f = fixture();
        // No contact is read before the address is taken away again.
        let before = empty_calendar(&f, "before");
        meet(&f, before, "ann", ANN);
        meet(&f, before, "bob", BOB);
        save(&f, bob());
        let during = empty_calendar(&f, "during");
        meet(&f, during, "ann", ANN);
        meet(&f, during, "bob", BOB);
        save(&f, vec![]);
        for cal in [before, during] {
            assert_eq!(listed(&f, cal), ["ann@example.org"]);
            meet(&f, cal, "again", BOB);
            assert_eq!(listed(&f, cal), ["ann@example.org", "bob@example.org"]);
        }
    }
}

#[test]
fn an_edit_to_what_became_the_users_own_address_is_dropped() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    meet(&f, cal, "ann", ANN);
    edit_contact(&f, cal, "ann@example.org", "alias@example.org", Some("X")).unwrap();
    set_alias_addresses(&f.store, f.account, &["Alias@example.org".into()]).unwrap();
    let contacts = contacts_of(&f, cal);
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].email, "ann@example.org");
    assert_eq!(contacts[0].name.as_deref(), Some("Ann Lee"));
    assert!(!contacts[0].edited);
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "ann@example.org", "name": "Ann Lee" }])
    );
}

#[test]
fn dropping_an_edit_never_shows_an_address_twice() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    meet(&f, cal, "ann", ANN);
    meet(&f, cal, "bob", BOB);
    edit_contact(&f, cal, "ann@example.org", "alias@example.org", None).unwrap();
    // The address Ann left is Bob's now.
    edit_contact(&f, cal, "bob@example.org", "ann@example.org", Some("Bob")).unwrap();
    set_alias_addresses(&f.store, f.account, &["alias@example.org".into()]).unwrap();
    let contacts = contacts_of(&f, cal);
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].email, "ann@example.org");
    assert_eq!(contacts[0].name.as_deref(), Some("Bob"));
    assert_eq!(suggested_now(&f, cal), ["ann@example.org"]);
}

#[test]
fn inviting_oneself_changes_no_learned_contact() {
    let mut f = fixture();
    let cal = calendar_with_ann_and_bob(&f);
    // Deleted as another person, before the address was the user's.
    let alias = "ATTENDEE:mailto:alias@example.org";
    meet(&f, cal, "alias", alias);
    contract::delete_learned_contact(&f.store, cal.raw(), "alias@example.org").unwrap();
    set_alias_addresses(&f.store, f.account, &["alias@example.org".into()]).unwrap();
    let before = (contacts_of(&f, cal), suggested_now(&f, cal));

    contract::update_event(
        &mut f.store,
        &id(cal, "mine", None),
        &inviting(vec![
            invited("ME@example.org"),
            invited("ALIAS@example.org"),
        ]),
        Scope::All,
        "UTC",
    )
    .unwrap();
    let day = from_now(7 * 24 * 60).strftime("%Y-%m-%d").to_string();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": cal.raw(), "title": "Kick-off",
        "start": format!("{day}T09:00"), "end": format!("{day}T10:00"),
        "attendees": [{"address": "Alias@example.org", "name": "I", "role": "required"}],
    }))
    .unwrap();
    contract::create_event(&mut f.store, &new, "UTC").unwrap();
    assert_eq!((contacts_of(&f, cal), suggested_now(&f, cal)), before);

    // Still deleted once it is somebody else's again.
    set_alias_addresses(&f.store, f.account, &[]).unwrap();
    meet(&f, cal, "later", alias);
    assert_eq!((contacts_of(&f, cal), suggested_now(&f, cal)), before);
}

#[test]
fn editing_a_contact_keeps_its_place_among_people_met_together() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    let cat = "ATTENDEE;CN=Cat:mailto:cat@example.org";
    store_people(&f, cal, "all", &["DTSTART:20260601T100000Z", ANN, BOB, cat]);
    edit_contact(&f, cal, "bob@example.org", "zed@example.org", Some("Zed")).unwrap();
    assert_eq!(
        suggested(&f, cal),
        json!([
            { "email": "ann@example.org", "name": "Ann Lee" },
            { "email": "zed@example.org", "name": "Zed" },
            { "email": "cat@example.org", "name": "Cat" },
        ])
    );
}

#[test]
fn a_subscriptions_contacts_can_be_edited() {
    let mut f = fixture();
    let cal = f
        .store
        .add_subscription(
            "https://feeds.example.org/team.ics",
            tca_core::store::SubscriptionKind::Feed,
            "Team",
            None,
        )
        .unwrap()
        .unwrap();
    meet(&f, cal, "ann", ANN);
    edit_contact(&f, cal, "ann@example.org", "new@example.org", Some("Ann")).unwrap();
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "new@example.org", "name": "Ann" }])
    );
}

#[test]
fn an_edited_contact_survives_a_restart_but_not_its_account() {
    let mut f = fixture();
    let cal = empty_calendar(&f, "people");
    meet(&f, cal, "ann", ANN);
    edit_contact(&f, cal, "ann@example.org", "new@example.org", Some("Ann")).unwrap();
    let before = contacts_of(&f, cal);
    f.store = Store::open(&f._dir.path().join("tca.db")).unwrap();
    assert_eq!(contacts_of(&f, cal), before);
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "new@example.org", "name": "Ann" }])
    );
    f.store.remove_account(f.account).unwrap();
    assert_eq!(contract::list_learned_contacts(&f.store).unwrap(), []);
}

#[test]
fn events_never_bring_a_deleted_contact_back() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    let home = empty_calendar(&f, "home");
    meet(&f, home, "ann", ANN);
    meet(&f, cal, "ann", ANN);
    meet(&f, cal, "bob", BOB);
    edit_contact(&f, cal, "ann@example.org", "new@example.org", Some("Ann")).unwrap();
    let delete = |email: &str| contract::delete_learned_contact(&f.store, cal.raw(), email);
    delete("NEW@example.org").unwrap();
    delete("bob@example.org").unwrap();
    assert_eq!(contacts_of(&f, cal), []);

    // Neither the address she was learned with nor the edited one returns.
    store_people(
        &f,
        cal,
        "later",
        &[
            "DTSTART:20261201T100000Z",
            ANN,
            "ATTENDEE;CN=New:mailto:New@example.org",
            BOB,
            "ATTENDEE;CN=Cat:mailto:cat@example.org",
        ],
    );
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "cat@example.org", "name": "Cat" }])
    );
    assert_eq!(contacts_of(&f, cal).len(), 1);
    // Another Calendar's contact is another contact.
    assert_eq!(contacts_of(&f, home).len(), 1);

    for (calendar, email) in [(cal.raw(), "bob@example.org"), (9999, "cat@example.org")] {
        let err = contract::delete_learned_contact(&f.store, calendar, email).unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
    }
}

#[test]
fn inviting_a_deleted_contact_learns_it_anew() {
    let mut f = fixture();
    let cal = calendar_with_ann_and_bob(&f);
    contract::delete_learned_contact(&f.store, cal.raw(), "ann@example.org").unwrap();
    assert_eq!(suggested_now(&f, cal), ["bob@example.org"]);
    contract::update_event(
        &mut f.store,
        &id(cal, "mine", None),
        &inviting(vec![invited("ann@example.org")]),
        Scope::All,
        "UTC",
    )
    .unwrap();
    assert_eq!(
        suggested_now(&f, cal),
        ["ann@example.org", "bob@example.org"]
    );
    // Her old name was forgotten, and Events teach about her again.
    assert_eq!(contacts_of(&f, cal)[0].name, None);
    let start = from_now(-24 * 60).strftime("DTSTART:%Y%m%dT%H%M%SZ");
    store_people(&f, cal, "again", &[&start.to_string(), ANN]);
    let listed = contacts_of(&f, cal);
    assert_eq!(listed[0].name.as_deref(), Some("Ann Lee"));
    assert!(!listed[0].edited);
}

/// A Calendar on a scheduling server whose people were met before today:
/// Ann long ago, Bob yesterday.
fn calendar_with_ann_and_bob(f: &Fixture) -> CalendarId {
    f.store.set_account_scheduling(f.account, true).unwrap();
    let cal = empty_calendar(f, "people");
    for (uid, days, attendee) in [
        ("ann", 40, "ATTENDEE;CN=Ann Lee:mailto:ann@example.org"),
        ("bob", 1, "ATTENDEE;CN=Bob:mailto:bob@example.org"),
    ] {
        let start = from_now(-days * 24 * 60).strftime("DTSTART:%Y%m%dT%H%M%SZ");
        store_people(f, cal, uid, &[&start.to_string(), attendee]);
    }
    // An Event of the user's own, far ahead, to invite people to.
    let start = from_now(30 * 24 * 60).strftime("DTSTART:%Y%m%dT%H%M%SZ");
    store_people(f, cal, "mine", &[&start.to_string(), "SUMMARY:Mine"]);
    cal
}

/// The addresses suggested at this very moment, in order.
fn suggested_now(f: &Fixture, cal: CalendarId) -> Vec<String> {
    let now = jiff::Timestamp::now().to_string();
    contract::list_attendee_suggestions(&f.store, cal.raw(), &now)
        .unwrap()
        .into_iter()
        .map(|person| person.email)
        .collect()
}

#[test]
fn inviting_someone_to_an_event_suggests_them_first() {
    let mut f = fixture();
    let cal = calendar_with_ann_and_bob(&f);
    assert_eq!(
        suggested_now(&f, cal),
        ["bob@example.org", "ann@example.org"]
    );

    contract::update_event(
        &mut f.store,
        &id(cal, "mine", None),
        &inviting(vec![invited("ANN@example.org")]),
        Scope::All,
        "UTC",
    )
    .unwrap();

    let now = jiff::Timestamp::now().to_string();
    assert_eq!(
        json_of(contract::list_attendee_suggestions(&f.store, cal.raw(), &now).unwrap()),
        json!([
            // Invited without a name, Ann keeps the one she was met by.
            { "email": "ann@example.org", "name": "Ann Lee" },
            { "email": "bob@example.org", "name": "Bob" },
        ])
    );
}

#[test]
fn someone_new_is_suggested_as_soon_as_a_planned_event_invites_them() {
    let mut f = fixture();
    let cal = calendar_with_ann_and_bob(&f);
    let day = from_now(7 * 24 * 60).strftime("%Y-%m-%d").to_string();
    let new: NewEvent = serde_json::from_value(json!({
        "calendarId": cal.raw(), "title": "Kick-off",
        "start": format!("{day}T09:00"), "end": format!("{day}T10:00"),
        "attendees": [
            {"address": "dana@example.org", "name": "Dana", "role": "required"},
        ],
    }))
    .unwrap();
    contract::create_event(&mut f.store, &new, "UTC").unwrap();

    assert_eq!(
        suggested_now(&f, cal),
        ["dana@example.org", "bob@example.org", "ann@example.org"]
    );
    // Only in the Calendar they were invited in.
    assert!(!suggested_now(&f, f.cal).contains(&"dana@example.org".to_owned()));
}

#[test]
fn only_adding_someone_counts_as_inviting_them() {
    let mut f = fixture();
    let cal = calendar_with_ann_and_bob(&f);
    let start = from_now(20 * 24 * 60).strftime("DTSTART:%Y%m%dT%H%M%SZ");
    // Synced with Ann already on it: the user added nobody.
    store_people(
        &f,
        cal,
        "standing",
        &[
            &start.to_string(),
            "ORGANIZER:mailto:me@example.org",
            "ATTENDEE:mailto:ann@example.org",
        ],
    );
    let optional = AttendeeInput {
        role: AttendeeRole::Optional,
        ..invited("ann@example.org")
    };
    for (before, after) in [
        (vec![invited("ann@example.org")], vec![optional.clone()]),
        (vec![optional], vec![]),
    ] {
        contract::update_event(
            &mut f.store,
            &id(cal, "standing", None),
            &EventFields {
                attendees: Some(AttendeesEdit { before, after }),
                ..EventFields::default()
            },
            Scope::All,
            "UTC",
        )
        .unwrap();
        assert_eq!(
            suggested_now(&f, cal),
            ["bob@example.org", "ann@example.org"]
        );
    }
}

#[test]
fn a_name_that_is_the_address_is_never_suggested() {
    let mut f = fixture();
    let cal = calendar_with_ann_and_bob(&f);
    let start = from_now(-24 * 60).strftime("DTSTART:%Y%m%dT%H%M%SZ");
    store_people(
        &f,
        cal,
        "echoed",
        &[
            &start.to_string(),
            "ATTENDEE;CN=ANN@example.org:mailto:ann@example.org",
            "ATTENDEE;CN=cat@example.org:mailto:Cat@example.org",
        ],
    );
    let dana = AttendeeInput {
        name: Some(" Dana@Example.org ".into()),
        ..invited("dana@example.org")
    };
    contract::update_event(
        &mut f.store,
        &id(cal, "mine", None),
        &inviting(vec![dana]),
        Scope::All,
        "UTC",
    )
    .unwrap();

    let now = jiff::Timestamp::now().to_string();
    let found = json_of(contract::list_attendee_suggestions(&f.store, cal.raw(), &now).unwrap());
    let name_of = |email: &str| {
        let people = found.as_array().unwrap();
        let person = people.iter().find(|person| person["email"] == email);
        person.unwrap()["name"].clone()
    };
    // The name Ann was met by stays; the others are known by address alone.
    assert_eq!(name_of("ann@example.org"), json!("Ann Lee"));
    assert_eq!(name_of("Cat@example.org"), json!(null));
    assert_eq!(name_of("dana@example.org"), json!(null));
}

#[test]
fn a_plan_with_someone_met_repeatedly_does_not_reorder_them_until_it_starts() {
    let f = fixture();
    let cal = empty_calendar(&f, "people");
    let day = 24 * 60;
    for (uid, minutes, attendee) in [
        ("ann-1", -40 * day, "ATTENDEE;CN=Ann:mailto:ann@example.org"),
        ("bob", -20 * day, "ATTENDEE;CN=Bob:mailto:bob@example.org"),
        ("ann-2", -10 * day, "ATTENDEE;CN=Ann:mailto:ann@example.org"),
        ("cat", -5 * day, "ATTENDEE;CN=Cat:mailto:cat@example.org"),
        ("plan", 10 * day, "ATTENDEE;CN=Ann:mailto:ann@example.org"),
    ] {
        let start = from_now(minutes).strftime("DTSTART:%Y%m%dT%H%M%SZ");
        store_people(&f, cal, uid, &[&start.to_string(), attendee]);
    }
    assert_eq!(
        suggested_now(&f, cal),
        ["cat@example.org", "ann@example.org", "bob@example.org"]
    );
    let later = from_now(11 * day).to_string();
    let first = &contract::list_attendee_suggestions(&f.store, cal.raw(), &later).unwrap()[0];
    assert_eq!(first.email, "ann@example.org");
}

#[test]
fn an_event_teaches_its_people_from_the_moment_it_starts() {
    let f = fixture();
    let cal = empty_calendar(&f, "starts");
    store_people(
        &f,
        cal,
        "zoned",
        &[
            // 15:00 UTC.
            "DTSTART;TZID=America/New_York:20261214T100000",
            "ATTENDEE:mailto:zoned@example.org",
        ],
    );
    let at = |now: &str| {
        contract::list_attendee_suggestions(&f.store, cal.raw(), now)
            .unwrap()
            .len()
    };
    assert_eq!(at("2026-12-13T15:00:00Z"), 0);
    assert_eq!(at("2026-12-14T14:59:59Z"), 0);
    assert_eq!(at("2026-12-14T15:00:00Z"), 1);
}

#[test]
fn an_added_date_before_the_first_one_counts_as_the_start() {
    let f = fixture();
    let cal = empty_calendar(&f, "rdate");
    store_people(
        &f,
        cal,
        "rdate",
        &[
            "DTSTART:20270301T100000Z",
            "DURATION:PT1H",
            "RDATE:20260301T100000Z",
            "ATTENDEE:mailto:ann@example.org",
        ],
    );
    assert_eq!(
        suggested(&f, cal),
        json!([{ "email": "ann@example.org", "name": null }])
    );
}

#[test]
fn an_invitation_to_single_occurrences_teaches_its_people() {
    let f = fixture();
    let cal = empty_calendar(&f, "single");
    // The server sends only the invited Occurrences, never the Series.
    store_people(
        &f,
        cal,
        "single",
        &[
            "RECURRENCE-ID;TZID=America/New_York:20261214T090000",
            "DTSTART;TZID=America/New_York:20261214T100000",
            "DTEND;TZID=America/New_York:20261214T110000",
            "ORGANIZER;CN=Olga Boss:mailto:olga@example.org",
            "END:VEVENT",
            "BEGIN:VEVENT",
            "UID:single",
            "DTSTAMP:20261201T000000Z",
            "RECURRENCE-ID;TZID=America/New_York:20270114T090000",
            "DTSTART;TZID=America/New_York:20270114T100000",
            "DTEND;TZID=America/New_York:20270114T110000",
            "ORGANIZER;CN=Olga Boss:mailto:olga@example.org",
        ],
    );
    let at =
        |now: &str| json_of(contract::list_attendee_suggestions(&f.store, cal.raw(), now).unwrap());
    assert_eq!(at("2026-12-14T14:59:59Z"), json!([]));
    assert_eq!(
        at("2026-12-14T15:00:00Z"),
        json!([{ "email": "olga@example.org", "name": "Olga Boss" }])
    );
}
