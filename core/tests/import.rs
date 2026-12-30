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

#[test]
fn import_preview_handles_floating_and_excluded_first_occurrences() {
    let mut f = fixture();
    let floating = ics("BEGIN:VEVENT\r\n\
         UID:floating@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART:20261218T130000\r\n\
         DTEND:20261218T140000\r\n\
         SUMMARY:Floating\r\n\
         END:VEVENT\r\n");
    let left_out = floating.replace("DTEND", "EXDATE:20261218T130000\r\nDTEND");
    for file in [floating, left_out] {
        let preview =
            json_of(contract::preview_ics_import(file.as_bytes(), "Europe/Berlin").unwrap());
        assert_eq!(preview["events"][0]["start"], "2026-12-18T13:00");
        assert_eq!(preview["events"][0]["end"], "2026-12-18T14:00");
    }

    let excluded = ics("BEGIN:VEVENT\r\n\
         UID:excluded@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART:20261218T130000Z\r\n\
         DTEND:20261218T140000Z\r\n\
         EXDATE:20261218T130000Z\r\n\
         SUMMARY:Excluded\r\n\
         END:VEVENT\r\n");
    let preview =
        json_of(contract::preview_ics_import(excluded.as_bytes(), "Europe/Berlin").unwrap());
    assert_eq!(preview["events"][0]["start"], "2026-12-18T14:00");
    assert_eq!(preview["events"][0]["end"], "2026-12-18T15:00");

    let all_day_excluded = ics("BEGIN:VEVENT\r\n\
         UID:all-day-excluded@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART;VALUE=DATE:20261218\r\n\
         DTEND;VALUE=DATE:20261219\r\n\
         EXDATE;VALUE=DATE:20261218\r\n\
         SUMMARY:Excluded day\r\n\
         END:VEVENT\r\n");
    let preview = json_of(
        contract::preview_ics_import(all_day_excluded.as_bytes(), "Europe/Berlin").unwrap(),
    );
    assert_eq!(preview["events"][0]["allDay"], true);
    assert_eq!(preview["events"][0]["start"], "2026-12-18");
    assert_eq!(preview["events"][0]["end"], "2026-12-19");

    // The import still queues the Event, using the written span.
    let report = json_of(
        contract::import_ics(
            &mut f.store,
            f.cal.raw(),
            all_day_excluded.as_bytes(),
            "Europe/Berlin",
        )
        .unwrap(),
    );
    assert_eq!(report["imported"].as_array().unwrap().len(), 1);
    let local = f
        .store
        .local_event(f.cal, "all-day-excluded@example.org")
        .unwrap()
        .unwrap();
    assert!(local.event.is_all_day());
}

#[test]
fn import_preview_lists_skipped_components_and_events_without_uids() {
    let file = ics("BEGIN:VEVENT\r\n\
         UID:kept@example.org\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART:20261218T130000Z\r\n\
         DTEND:20261218T140000Z\r\n\
         SUMMARY:Kept\r\n\
         END:VEVENT\r\n\
         BEGIN:VTODO\r\n\
         UID:task@example.org\r\n\
         SUMMARY:A task\r\n\
         END:VTODO\r\n\
         BEGIN:VEVENT\r\n\
         DTSTAMP:20260101T000000Z\r\n\
         DTSTART:20261218T150000Z\r\n\
         DTEND:20261218T160000Z\r\n\
         SUMMARY:No uid\r\n\
         END:VEVENT\r\n");
    let preview = json_of(contract::preview_ics_import(file.as_bytes(), "UTC").unwrap());
    assert_eq!(preview["events"].as_array().unwrap().len(), 1);
    let skipped = preview["skipped"].as_array().unwrap();
    assert!(
        skipped.iter().any(|skip| skip["reason"]
            .as_str()
            .unwrap()
            .contains("can't be imported")),
        "{skipped:?}"
    );
    assert!(
        skipped
            .iter()
            .any(|skip| skip["reason"].as_str().unwrap().contains("without a UID")),
        "{skipped:?}"
    );
}

#[test]
fn import_preview_reports_files_with_no_events() {
    let tasks = ics("BEGIN:VTODO\r\n\
         UID:task@example.org\r\n\
         SUMMARY:A task\r\n\
         END:VTODO\r\n");
    let preview = json_of(contract::preview_ics_import(tasks.as_bytes(), "UTC").unwrap());
    assert!(preview["events"].as_array().unwrap().is_empty());
    assert_eq!(
        preview["skipped"][0]["reason"],
        "The file holds no Events, only tasks"
    );

    let empty = ics("");
    let preview = json_of(contract::preview_ics_import(empty.as_bytes(), "UTC").unwrap());
    assert!(preview["events"].as_array().unwrap().is_empty());
    assert_eq!(preview["skipped"][0]["reason"], "The file holds no Events");
}

#[test]
fn import_ics_into_a_calendar_that_is_gone_imports_nothing() {
    let mut f = fixture();
    let err =
        contract::import_ics(&mut f.store, f.cal.raw() + 1, TWO.as_bytes(), "UTC").unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert!(err.message.contains("no longer exists"), "{}", err.message);
    assert!(f.store.pending_changes().unwrap().is_empty());
}

/// Two Events, `First` and `Second`.
const TWO: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:first@example.org\r\nDTSTAMP:20260101T000000Z\r\n\
DTSTART:20261218T130000Z\r\nDTEND:20261218T140000Z\r\nSUMMARY:First\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:second@example.org\r\nDTSTAMP:20260101T000000Z\r\n\
DTSTART:20261219T130000Z\r\nDTEND:20261219T140000Z\r\nSUMMARY:Second\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";

/// A store that stops taking writes ends the import: the report names every
/// Event left out, and nothing is half-queued.
#[test]
fn an_import_the_store_stops_names_every_event_left_out() {
    let mut f = fixture();
    rusqlite::Connection::open(f._dir.path().join("tca.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON pending_changes
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();

    let report =
        json_of(contract::import_ics(&mut f.store, f.cal.raw(), TWO.as_bytes(), "UTC").unwrap());
    assert_eq!(report["imported"], json!([]));
    let skipped = report["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    for (skip, title) in skipped.iter().zip(["First", "Second"]) {
        assert_eq!(skip["summary"], title);
        let reason = skip["reason"].as_str().unwrap();
        assert!(reason.starts_with("the import stopped: "), "{reason}");
    }
    assert!(f.store.pending_changes().unwrap().is_empty());
}
