// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Importing `.ics` files (#433): the `import` module's behavior suite.
//! The contract suite keeps the wire-level preview shape.

use serde_json::{Value, json};
use tca_core::{
    contract::{self, CalendarRangeQuery, ErrorKind},
    store::{AccountId, CalendarId, NewAccount, Store},
};

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    cal: CalendarId,
    account: AccountId,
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

fn json_of(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap()
}

fn titles(range: &Value) -> Vec<&str> {
    range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|occurrence| occurrence["title"].as_str().unwrap())
        .collect()
}

fn ics(body: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{body}END:VCALENDAR\r\n")
}

#[test]
fn import_ics_queues_a_create_that_shows_at_once() {
    let mut f = fixture();
    let file = ics("BEGIN:VEVENT\r\n\
         UID:imported@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART:20261218T130000Z\r\n\
         DTEND:20261218T140000Z\r\n\
         SUMMARY:Imported lunch\r\n\
         END:VEVENT\r\n");
    let preview = json_of(contract::preview_ics_import(file.as_bytes(), "Europe/Berlin").unwrap());
    assert_eq!(preview["events"][0]["uid"], "imported@example.org");
    assert_eq!(preview["events"][0]["summary"], "Imported lunch");
    assert_eq!(preview["events"][0]["allDay"], false);
    assert_eq!(preview["events"][0]["series"], false);
    // Wall clock in the Display zone: 13:00Z is 14:00 in Berlin (winter).
    assert_eq!(preview["events"][0]["start"], "2026-12-18T14:00");
    assert_eq!(preview["events"][0]["end"], "2026-12-18T15:00");
    assert_eq!(preview["skipped"], json!([]));

    let report = json_of(
        contract::import_ics(&mut f.store, f.cal.raw(), file.as_bytes(), "Europe/Berlin").unwrap(),
    );
    assert_eq!(report["imported"][0]["uid"], "imported@example.org");
    assert!(
        report["imported"][0]["href"]
            .as_str()
            .unwrap()
            .ends_with(".ics")
    );
    assert_eq!(report["skipped"], json!([]));
    let range =
        json_of(contract::get_calendar_range(&f.store, &week(f.cal, "Europe/Berlin")).unwrap());
    assert!(titles(&range).contains(&"Imported lunch"));

    // The same file again: the UID is already live, so it is skipped.
    let report = json_of(
        contract::import_ics(&mut f.store, f.cal.raw(), file.as_bytes(), "Europe/Berlin").unwrap(),
    );
    assert_eq!(report["imported"], json!([]));
    assert!(
        report["skipped"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("already")
    );
    // Nothing queued a second time.
    assert_eq!(f.store.pending_changes().unwrap().len(), 1);

    // The same UID in another Calendar is a different Event.
    let home = f
        .store
        .add_calendar(f.account, "/dav/calendars/me/home/", "Home")
        .unwrap();
    let report = json_of(
        contract::import_ics(&mut f.store, home.raw(), file.as_bytes(), "Europe/Berlin").unwrap(),
    );
    assert_eq!(report["imported"][0]["uid"], "imported@example.org");
}

#[test]
fn import_ics_keeps_an_all_day_event_all_day_and_its_reminder() {
    let mut f = fixture();
    let file = ics("BEGIN:VEVENT\r\n\
         UID:allday-import@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART;VALUE=DATE:20261217\r\n\
         DTEND;VALUE=DATE:20261218\r\n\
         SUMMARY:Imported offsite\r\n\
         BEGIN:VALARM\r\n\
         ACTION:DISPLAY\r\n\
         TRIGGER:-PT15M\r\n\
         DESCRIPTION:Soon\r\n\
         END:VALARM\r\n\
         END:VEVENT\r\n");
    let preview = json_of(contract::preview_ics_import(file.as_bytes(), "UTC").unwrap());
    assert_eq!(preview["events"][0]["allDay"], true);
    assert_eq!(preview["events"][0]["start"], "2026-12-17");
    assert_eq!(preview["events"][0]["end"], "2026-12-18");
    contract::import_ics(&mut f.store, f.cal.raw(), file.as_bytes(), "UTC").unwrap();
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let card = range["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["title"] == "Imported offsite")
        .unwrap();
    assert_eq!(card["allDay"], true);
    // The file's own reminder survives; the Calendar's default is not added.
    let local = f
        .store
        .local_event(f.cal, "allday-import@example.org")
        .unwrap()
        .unwrap();
    assert_eq!(local.event.reminder_offsets(""), vec![15]);
}

#[test]
fn import_ics_keeps_a_series_with_its_override() {
    let mut f = fixture();
    let file = ics("BEGIN:VEVENT\r\n\
         UID:imported-series@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART:20261215T100000Z\r\n\
         DTEND:20261215T110000Z\r\n\
         SUMMARY:Imported daily\r\n\
         RRULE:FREQ=DAILY;COUNT=3\r\n\
         END:VEVENT\r\n\
         BEGIN:VEVENT\r\n\
         UID:imported-series@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         RECURRENCE-ID:20261216T100000Z\r\n\
         DTSTART:20261216T120000Z\r\n\
         DTEND:20261216T130000Z\r\n\
         SUMMARY:Imported daily, moved\r\n\
         END:VEVENT\r\n");
    let preview = json_of(contract::preview_ics_import(file.as_bytes(), "UTC").unwrap());
    assert_eq!(preview["events"].as_array().unwrap().len(), 1);
    assert_eq!(preview["events"][0]["series"], true);
    let report =
        json_of(contract::import_ics(&mut f.store, f.cal.raw(), file.as_bytes(), "UTC").unwrap());
    assert_eq!(report["imported"].as_array().unwrap().len(), 1);
    let range = json_of(contract::get_calendar_range(&f.store, &week(f.cal, "UTC")).unwrap());
    let found: Vec<&str> = titles(&range)
        .into_iter()
        .filter(|title| title.starts_with("Imported daily"))
        .collect();
    assert_eq!(
        found,
        ["Imported daily", "Imported daily, moved", "Imported daily"]
    );
}

#[test]
fn import_ics_refuses_a_read_only_calendar_and_an_unreadable_file() {
    let mut f = fixture();
    let file = ics("BEGIN:VEVENT\r\n\
         UID:refused@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART:20261218T130000Z\r\n\
         DTEND:20261218T140000Z\r\n\
         END:VEVENT\r\n");
    f.store.set_calendar_read_only(f.cal, true).unwrap();
    let err = contract::import_ics(&mut f.store, f.cal.raw(), file.as_bytes(), "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::ReadOnly);
    assert!(err.message.contains("read-only"));

    f.store.set_calendar_read_only(f.cal, false).unwrap();
    let err =
        contract::import_ics(&mut f.store, f.cal.raw(), b"not a calendar", "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    let err = contract::preview_ics_import(b"not a calendar", "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(f.store.pending_changes().unwrap().is_empty());
}
