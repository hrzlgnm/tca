// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Core Reminder planning (#387): the plan settles before it asks for a
//! show, retries a failed show once, and batches summaries.

use std::{sync::Mutex, time::Duration};

use jiff::Timestamp;
use tca_core::{
    contract,
    logging::Level,
    reminders::Planner,
    store::{CalendarId, NewAccount, Store},
};

const REFRESH: Duration = Duration::from_secs(15);

struct Fixture {
    _dir: tempfile::TempDir,
    store: Mutex<Store>,
    cal: CalendarId,
}

fn fixture() -> Fixture {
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
    Fixture {
        _dir: dir,
        store: Mutex::new(store),
        cal,
    }
}

/// An Event with one display alarm `minutes` before its start.
fn event(uid: &str, start: &str, end: &str, minutes: i64) -> String {
    format!(
        "BEGIN:VCALENDAR\r\n\
        VERSION:2.0\r\n\
        PRODID:-//tca//tests//EN\r\n\
        BEGIN:VEVENT\r\n\
        UID:{uid}\r\n\
        DTSTAMP:20261201T000000Z\r\n\
        DTSTART:{start}\r\n\
        DTEND:{end}\r\n\
        SUMMARY:{uid}\r\n\
        BEGIN:VALARM\r\n\
        ACTION:DISPLAY\r\n\
        DESCRIPTION:Reminder\r\n\
        TRIGGER:-PT{minutes}M\r\n\
        END:VALARM\r\n\
        END:VEVENT\r\n\
        END:VCALENDAR\r\n"
    )
}

impl Fixture {
    fn store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap()
    }

    fn connection(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self._dir.path().join("tca.db")).unwrap()
    }

    fn record(&self, uid: &str, start: &str, end: &str, minutes: i64) {
        let raw = event(uid, start, end, minutes);
        self.store()
            .record_server_copy(
                self.cal,
                &format!("/dav/calendars/me/work/{uid}.ics"),
                Some("\"1\""),
                raw.as_bytes(),
            )
            .unwrap();
    }

    /// The recorded action for `uid` at `trigger`, if any.
    fn action(&self, uid: &str, trigger: &str) -> Option<String> {
        let trigger = trigger.parse::<Timestamp>().unwrap().as_second();
        self.store()
            .reminder_action(self.cal, uid, "", trigger)
            .unwrap()
            .map(|action| action.action)
    }
}

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn planner(previous: &str) -> Planner {
    Planner::new(at(previous), REFRESH)
}

#[test]
fn a_due_reminder_is_settled_before_it_is_shown_and_not_planned_twice() {
    let f = fixture();
    f.record("a@tca", "20261214T100000Z", "20261214T110000Z", 10);
    let mut planner = planner("2026-12-14T09:49:00Z");

    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:51:00Z"), "UTC");
    assert_eq!(plan.notifications.len(), 1);
    let notification = &plan.notifications[0];
    assert_eq!(notification.reminders[0].title, "a@tca");
    assert!(!notification.summary);
    assert_eq!(notification.reminders.len(), 1);
    // Settled before the shell showed it: a crash right after the show
    // still finds it recorded.
    assert_eq!(
        f.action("a@tca", "2026-12-14T09:50:00Z").as_deref(),
        Some("fired")
    );
    planner.shown(notification.id);

    // The record holds it back on the next window.
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:52:00Z"), "UTC");
    assert!(plan.notifications.is_empty());
}

#[test]
fn a_failed_show_is_undone_and_retried_once() {
    let f = fixture();
    f.record("a@tca", "20261214T100000Z", "20261214T110000Z", 10);
    let mut planner = planner("2026-12-14T09:49:00Z");

    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:51:00Z"), "UTC");
    assert_eq!(plan.notifications.len(), 1);
    let id = plan.notifications[0].id;
    planner.failed(&f.store, id);
    // The record is undone, so the Reminder is due again.
    assert_eq!(f.action("a@tca", "2026-12-14T09:50:00Z"), None);

    // The window is pulled back to the failed delivery: retried.
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:52:00Z"), "UTC");
    assert_eq!(plan.notifications.len(), 1);
    planner.failed(&f.store, plan.notifications[0].id);

    // A second failure is not retried again: the record keeps it once.
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:53:00Z"), "UTC");
    assert!(plan.notifications.is_empty());
}

#[test]
fn an_ended_event_is_not_delivered() {
    let f = fixture();
    f.record("ended@tca", "20261214T094500Z", "20261214T095000Z", 5);
    let mut planner = planner("2026-12-14T09:30:00Z");
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:55:00Z"), "UTC");
    assert!(plan.notifications.is_empty());
    assert_eq!(f.action("ended@tca", "2026-12-14T09:40:00Z"), None);
}

#[test]
fn more_than_three_due_reminders_batch_into_one_summary() {
    let f = fixture();
    for (uid, minute) in [("a@tca", 50), ("b@tca", 51), ("c@tca", 52), ("d@tca", 53)] {
        f.record(
            uid,
            &format!("20261214T09{minute}00Z"),
            "20261214T110000Z",
            0,
        );
    }
    // The Events above are their own alarms at their start; plan over them.
    let mut planner = planner("2026-12-14T09:49:00Z");
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:54:00Z"), "UTC");
    assert_eq!(plan.notifications.len(), 1);
    let summary = &plan.notifications[0];
    assert!(summary.summary);
    assert_eq!(summary.reminders.len(), 4);
    for uid in ["a@tca", "b@tca", "c@tca", "d@tca"] {
        let trigger = match uid {
            "a@tca" => "2026-12-14T09:50:00Z",
            "b@tca" => "2026-12-14T09:51:00Z",
            "c@tca" => "2026-12-14T09:52:00Z",
            _ => "2026-12-14T09:53:00Z",
        };
        assert_eq!(f.action(uid, trigger).as_deref(), Some("fired"), "{uid}");
    }
    planner.shown(summary.id);
}

#[test]
fn a_snoozed_reminder_is_delivered_at_its_deadline() {
    let f = fixture();
    f.record("a@tca", "20261214T100000Z", "20261214T110000Z", 10);
    let mut planner = planner("2026-12-14T09:49:00Z");
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:51:00Z"), "UTC");
    assert_eq!(plan.notifications.len(), 1);
    planner.shown(plan.notifications[0].id);

    contract::snooze_reminder(
        &f.store(),
        f.cal.raw(),
        "a@tca",
        None,
        "2026-12-14T09:50:00Z",
        "2026-12-14T09:56:00Z",
    )
    .unwrap();
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:57:00Z"), "UTC");
    assert_eq!(plan.notifications.len(), 1);
}

#[test]
fn hidden_still_plans_but_disabled_and_gone_do_not() {
    for state in ["hidden", "disabled", "gone"] {
        let f = fixture();
        f.record("a@tca", "20261214T100000Z", "20261214T110000Z", 10);
        match state {
            "hidden" => {
                f.store().set_calendar_hidden(f.cal, true).unwrap();
            }
            "disabled" => {
                f.store().set_calendar_disabled(f.cal, true).unwrap();
            }
            _ => {
                f.store().mark_calendar_gone(f.cal).unwrap();
            }
        }
        let mut planner = planner("2026-12-14T09:49:00Z");
        let plan = planner.plan(Some(&f.store), at("2026-12-14T09:51:00Z"), "UTC");
        let expected = if state == "hidden" { 1 } else { 0 };
        assert_eq!(plan.notifications.len(), expected, "{state}");
    }
}

#[test]
fn the_look_ahead_wakes_for_the_next_trigger_within_the_cap() {
    let f = fixture();
    f.record("later@tca", "20261214T095210Z", "20261214T110000Z", 1);
    let mut planner = planner("2026-12-14T09:49:00Z");
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:51:00Z"), "UTC");
    assert!(plan.notifications.is_empty());
    assert_eq!(plan.next_wake, Some(at("2026-12-14T09:51:10Z")));
}

#[test]
fn a_plan_that_could_not_run_keeps_its_window_for_the_next_tick() {
    let f = fixture();
    f.record("a@tca", "20261214T100000Z", "20261214T110000Z", 10);
    let mut planner = planner("2026-12-14T09:49:00Z");
    // No store: nothing is planned, and the due Reminder must not be skipped.
    let plan = planner.plan(None, at("2026-12-14T09:51:00Z"), "UTC");
    assert!(plan.notifications.is_empty());
    // The store is back: the same window is planned again.
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:52:00Z"), "UTC");
    assert_eq!(plan.notifications.len(), 1);
    assert_eq!(plan.notifications[0].reminders[0].title, "a@tca");
}

#[test]
fn a_plan_after_a_large_pull_leaves_no_backlog_to_expand() {
    let f = fixture();
    for n in 0..200 {
        f.record(
            &format!("e{n}@tca"),
            "20261214T100000Z",
            "20261214T110000Z",
            10,
        );
    }
    // The projection reaches a year around the real clock, not a fixed date.
    let now = Timestamp::now();
    let mut planner = Planner::new(now, REFRESH);
    planner.plan(Some(&f.store), now, "UTC");

    // Counted beside the store: a projection read would build another slice.
    let unbuilt: i64 = f
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM resources WHERE reminder_known = 0",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unbuilt, 0, "the plan left Events unbuilt");
}

#[test]
fn a_projection_error_while_a_plan_works_off_the_backlog_is_logged() {
    let f = fixture();
    f.record("a@tca", "20261214T100000Z", "20261214T110000Z", 10);
    f.connection()
        .execute_batch("DROP TABLE reminder_firings")
        .unwrap();

    let now = Timestamp::now();
    let (_plan, records) =
        tca_core::logging::capture(|| Planner::new(now, REFRESH).plan(Some(&f.store), now, "UTC"));
    let warnings = records
        .iter()
        .filter(|record| record.level == Level::Warn)
        .count();
    assert_eq!(warnings, 2, "the backlog's read and the plan's own");
}

impl Fixture {
    /// Makes the store refuse `change` on Reminder records, as a full disk would.
    fn break_records(&self, change: &str) {
        self.connection()
            .execute_batch(&format!(
                "CREATE TRIGGER broken BEFORE {change}
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END"
            ))
            .unwrap();
    }

    fn repair_records(&self) {
        self.connection()
            .execute_batch("DROP TRIGGER broken")
            .unwrap();
    }
}

fn titles(plan: &tca_core::reminders::Plan) -> Vec<&str> {
    plan.notifications
        .iter()
        .flat_map(|notification| &notification.reminders)
        .map(|reminder| reminder.title.as_str())
        .collect()
}

#[test]
fn a_reminder_that_cannot_be_recorded_is_not_shown_but_retried() {
    let f = fixture();
    f.record("a@tca", "20261214T100000Z", "20261214T110000Z", 10);
    let mut planner = planner("2026-12-14T09:49:00Z");
    f.break_records("INSERT ON reminder_actions");

    // Shown without a record, it would come back on every tick.
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:51:00Z"), "UTC");
    assert!(plan.notifications.is_empty());

    f.repair_records();
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:52:00Z"), "UTC");
    assert_eq!(titles(&plan), ["a@tca"]);
}

#[test]
fn a_summary_left_with_three_reminders_shows_each_on_its_own() {
    let f = fixture();
    for uid in ["a@tca", "b@tca", "c@tca", "d@tca"] {
        f.record(uid, "20261214T100000Z", "20261214T110000Z", 10);
    }
    let mut planner = planner("2026-12-14T09:49:00Z");
    f.break_records("INSERT ON reminder_actions WHEN NEW.uid = 'b@tca'");

    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:51:00Z"), "UTC");
    assert_eq!(plan.notifications.len(), 3);
    assert!(plan.notifications.iter().all(|one| !one.summary));
    assert_eq!(titles(&plan), ["a@tca", "c@tca", "d@tca"]);
    for notification in &plan.notifications {
        planner.shown(notification.id);
    }

    // Only the one left out is due again.
    f.repair_records();
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:52:00Z"), "UTC");
    assert_eq!(titles(&plan), ["b@tca"]);
}

#[test]
fn a_failed_show_that_cannot_be_undone_is_warned_about() {
    let f = fixture();
    f.record("a@tca", "20261214T100000Z", "20261214T110000Z", 10);
    let mut planner = planner("2026-12-14T09:49:00Z");
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:51:00Z"), "UTC");
    f.break_records("DELETE ON reminder_actions");

    let id = plan.notifications[0].id;
    let ((), records) = tca_core::logging::capture(|| planner.failed(&f.store, id));
    assert_eq!(
        records
            .iter()
            .filter(|record| record.level == Level::Warn)
            .count(),
        1
    );
    // Its record is still there, so it stays held back.
    assert_eq!(
        f.action("a@tca", "2026-12-14T09:50:00Z").as_deref(),
        Some("fired")
    );
}

#[test]
fn a_notification_answered_twice_changes_nothing() {
    let f = fixture();
    f.record("a@tca", "20261214T100000Z", "20261214T110000Z", 10);
    let mut planner = planner("2026-12-14T09:49:00Z");
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:51:00Z"), "UTC");
    let id = plan.notifications[0].id;
    planner.shown(id);

    planner.failed(&f.store, id);
    planner.shown(id);
    assert_eq!(
        f.action("a@tca", "2026-12-14T09:50:00Z").as_deref(),
        Some("fired")
    );
    let plan = planner.plan(Some(&f.store), at("2026-12-14T09:52:00Z"), "UTC");
    assert!(plan.notifications.is_empty());
}
