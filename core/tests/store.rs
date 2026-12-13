// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The local store (ADR 0006), through its public API only.

use std::{fs, path::Path};

use jiff::{Timestamp, tz::TimeZone};
use serde_json::json;
use tca_core::store::{CalendarId, ChangeState, NewAccount, OpenError, Store, Target};

const STANDUP: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T090000Z\r\n\
DTEND:20261214T091500Z\r\n\
SUMMARY:Standup\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

fn calendar(store: &Store) -> CalendarId {
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            label: "Work".into(),
        })
        .unwrap();
    store
        .add_calendar(account, "/dav/calendars/me/work/", "Work")
        .unwrap()
}

fn summaries(store: &Store) -> Vec<String> {
    let window: std::ops::Range<Timestamp> =
        "2026-12-14T00:00:00Z".parse().unwrap().."2026-12-15T00:00:00Z".parse().unwrap();
    store
        .occurrences(window, &TimeZone::UTC)
        .unwrap()
        .into_iter()
        .map(|stored| stored.occurrence.summary)
        .collect()
}

#[test]
fn a_server_copy_survives_a_reopen_in_a_private_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data/tca.db");
    {
        let store = Store::open(&path).unwrap();
        let cal = calendar(&store);
        store
            .record_server_copy(
                cal,
                "/dav/calendars/me/work/standup.ics",
                Some("\"1\""),
                STANDUP.as_bytes(),
            )
            .unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(summaries(&store), ["Standup"]);
    assert_private(&path);
}

#[cfg(unix)]
fn assert_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "{}", path.display());
}

#[cfg(not(unix))]
fn assert_private(_: &Path) {}

#[test]
fn a_store_from_a_newer_tca_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE future (x); PRAGMA user_version = 9999;")
            .unwrap();
    }
    let before = fs::read(&path).unwrap();
    let err = Store::open(&path)
        .err()
        .expect("a newer schema must be refused");
    assert!(
        matches!(err, OpenError::NewerSchema { found: 9999, .. }),
        "{err}"
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn a_corrupt_store_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    let garbage = b"this is not an SQLite database, but it is the user's data".repeat(100);
    fs::write(&path, &garbage).unwrap();
    let err = Store::open(&path)
        .err()
        .expect("a corrupt file must be refused");
    assert!(matches!(err, OpenError::Corrupt(_)), "{err}");
    assert_eq!(fs::read(&path).unwrap(), garbage);
}

const STANDUP_HREF: &str = "/dav/calendars/me/work/standup.ics";

fn store_with_standup() -> (tempfile::TempDir, Store, CalendarId) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let cal = calendar(&store);
    store
        .record_server_copy(cal, STANDUP_HREF, Some("\"1\""), STANDUP.as_bytes())
        .unwrap();
    (dir, store, cal)
}

#[test]
fn pending_changes_keep_their_order_intent_and_state() {
    let (_dir, mut store, cal) = store_with_standup();
    let target = Target {
        calendar: cal,
        href: STANDUP_HREF.into(),
        recurrence_id: String::new(),
    };
    let first = store
        .queue_change(&target, "retitle", &json!({"v": 1, "summary": "Daily"}))
        .unwrap();
    let second = store
        .queue_change(&target, "move", &json!({"v": 1, "by_minutes": 30}))
        .unwrap();
    store
        .mark_conflict(second, "the Event became read-only")
        .unwrap();

    let changes = store.pending_changes().unwrap();
    let ids: Vec<_> = changes.iter().map(|change| change.id).collect();
    assert_eq!(ids, [first, second]);
    assert_eq!(changes[0].target, target);
    assert_eq!(changes[0].kind, "retitle");
    assert_eq!(changes[0].intent, json!({"v": 1, "summary": "Daily"}));
    assert_eq!(changes[0].state, ChangeState::Pending);
    assert_eq!(
        changes[1].state,
        ChangeState::Conflict("the Event became read-only".into())
    );

    store.mark_reverted(second).unwrap();
    assert_eq!(
        store.pending_changes().unwrap()[1].state,
        ChangeState::Reverted
    );

    store.remove_change(first).unwrap();
    let left: Vec<_> = store
        .pending_changes()
        .unwrap()
        .iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(left, [second]);
}

#[test]
fn a_resource_gone_from_the_server_lingers_only_while_a_change_references_it() {
    let (_dir, mut store, cal) = store_with_standup();
    let review_href = "/dav/calendars/me/work/review.ics";
    let review = STANDUP
        .replace("standup@tca", "review@tca")
        .replace("Standup", "Review");
    store
        .record_server_copy(cal, review_href, None, review.as_bytes())
        .unwrap();
    let change = store
        .queue_change(
            &Target {
                calendar: cal,
                href: STANDUP_HREF.into(),
                recurrence_id: String::new(),
            },
            "retitle",
            &json!({"v": 1, "summary": "Daily"}),
        )
        .unwrap();

    store.record_server_deletion(cal, STANDUP_HREF).unwrap();
    store.record_server_deletion(cal, review_href).unwrap();

    assert!(summaries(&store).is_empty());
    assert!(store.server_copy(cal, review_href).unwrap().is_none());
    let tombstone = store.server_copy(cal, STANDUP_HREF).unwrap().unwrap();
    assert!(tombstone.deleted);
    assert_eq!(tombstone.raw, STANDUP.as_bytes());
    assert_eq!(store.pending_changes().unwrap().len(), 1);

    store.remove_change(change).unwrap();
    assert!(store.server_copy(cal, STANDUP_HREF).unwrap().is_none());
}

#[test]
fn a_server_copy_keeps_its_exact_bytes_and_etag() {
    let (_dir, store, cal) = store_with_standup();
    let copy = store.server_copy(cal, STANDUP_HREF).unwrap().unwrap();
    assert_eq!(copy.raw, STANDUP.as_bytes());
    assert_eq!(copy.etag.as_deref(), Some("\"1\""));
    assert!(!copy.deleted);
}

#[cfg(unix)]
#[test]
fn an_existing_store_readable_by_others_is_made_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    fs::write(&path, b"").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    drop(Store::open(&path).unwrap());
    assert_private(&path);
}

fn work_account() -> NewAccount {
    NewAccount {
        base_url: "https://dav.example.org/".into(),
        username: "me".into(),
        label: "Work".into(),
    }
}

#[test]
fn an_account_is_saved_with_its_calendars_and_found_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
    let id = store
        .add_account_with_calendars(
            &work_account(),
            &[("/dav/me/work/", "Work"), ("/dav/me/home/", "Home")],
        )
        .unwrap();

    assert_eq!(
        store
            .find_account("https://dav.example.org/", "me")
            .unwrap(),
        Some(id)
    );
    assert_eq!(
        store
            .find_account("https://dav.example.org/", "you")
            .unwrap(),
        None
    );
    let accounts = store.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, id);
    assert_eq!(accounts[0].account, work_account());
    assert_eq!(accounts[0].calendars, 2);
    assert!(!accounts[0].needs_login);
    assert_eq!(accounts[0].unsynced_changes, 0);
}

#[test]
fn needs_login_is_remembered_until_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    let mut store = Store::open(&path).unwrap();
    let id = store
        .add_account_with_calendars(&work_account(), &[])
        .unwrap();

    store.set_needs_login(id, true).unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert!(store.accounts().unwrap()[0].needs_login);

    store.set_needs_login(id, false).unwrap();
    assert!(!store.accounts().unwrap()[0].needs_login);
}

#[test]
fn removing_an_account_drops_its_calendars_and_unsynced_changes() {
    let (_dir, mut store, cal) = store_with_standup();
    let target = Target {
        calendar: cal,
        href: STANDUP_HREF.into(),
        recurrence_id: String::new(),
    };
    store
        .queue_change(&target, "retitle", &json!({"v": 1, "summary": "Daily"}))
        .unwrap();
    let conflict = store
        .queue_change(&target, "move", &json!({"v": 1, "by_minutes": 30}))
        .unwrap();
    store.mark_conflict(conflict, "gone").unwrap();
    let reverted = store
        .queue_change(&target, "move", &json!({"v": 1, "by_minutes": 15}))
        .unwrap();
    store.mark_reverted(reverted).unwrap();

    let account = &store.accounts().unwrap()[0];
    assert_eq!(
        account.unsynced_changes, 2,
        "pending and Conflict, not reverted"
    );

    store.remove_account(account.id).unwrap();
    assert!(store.accounts().unwrap().is_empty());
    assert!(store.pending_changes().unwrap().is_empty());
    assert!(summaries(&store).is_empty());
}
