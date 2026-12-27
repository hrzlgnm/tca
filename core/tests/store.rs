// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The local store (ADR 0006), through its public API only.

use std::{fs, path::Path};

use jiff::{Timestamp, tz::TimeZone};
use serde_json::json;
use tca_core::store::{
    CalendarId, ChangeState, NewAccount, OpenError, Store, StoredCalendar, SyncState, Target,
};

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
            email_address: "Work".into(),
        })
        .unwrap();
    store
        .add_calendar(account, "/dav/calendars/me/work/", "Work")
        .unwrap()
}

#[test]
fn an_account_remembers_scheduling_and_learned_status_support() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            email_address: "me@example.org".into(),
        })
        .unwrap();
    let read = |store: &Store| {
        let found = store.accounts().unwrap().into_iter().next().unwrap();
        (
            found.scheduling_available,
            found.scheduling_probed,
            found.schedule_status_written,
        )
    };
    // Nothing probed or learned yet.
    assert_eq!(read(&store), (false, false, None));
    store.set_account_scheduling(account, true).unwrap();
    store
        .set_account_schedule_status_written(account, false)
        .unwrap();
    // The probe ran, whatever it found.
    assert_eq!(read(&store), (true, true, Some(false)));
    // Self-correcting: a later Reply carrying SCHEDULE-STATUS flips it back.
    store
        .set_account_schedule_status_written(account, true)
        .unwrap();
    assert_eq!(read(&store), (true, true, Some(true)));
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
fn a_store_calendar_starts_not_gone() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            email_address: "Work".into(),
        })
        .unwrap();
    store.add_calendar(account, "/work/", "Work").unwrap();

    let calendars = store.all_calendars().unwrap();
    assert_eq!(calendars.len(), 1);
    assert!(!calendars[0].gone);
}

#[test]
fn new_calendars_get_the_first_unused_colours_and_a_chosen_colour_persists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    {
        let store = Store::open(&path).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me".into(),
                email_address: "Work".into(),
            })
            .unwrap();
        let first = store.add_calendar(account, "/work/", "Work").unwrap();
        let second = store.add_calendar(account, "/home/", "Home").unwrap();
        let calendars = store.all_calendars().unwrap();
        assert_eq!(
            calendars
                .iter()
                .map(|c| c.color.as_str())
                .collect::<Vec<_>>(),
            ["#6e56cf", "#0b8fd6"]
        );

        assert!(store.set_calendar_color(second, "#d63f8c").unwrap());
        assert!(!store.set_calendar_color(second, "#d63f8c").unwrap());
        assert_eq!(calendars[0].id, first);
    }
    let store = Store::open(&path).unwrap();
    let calendars = store.all_calendars().unwrap();
    assert_eq!(calendars[1].color, "#d63f8c");
}

#[test]
fn a_calendar_starts_shown_and_a_hidden_choice_survives_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    {
        let store = Store::open(&path).unwrap();
        let work = calendar(&store);
        assert!(!store.all_calendars().unwrap()[0].hidden);

        assert!(store.set_calendar_hidden(work, true).unwrap());
        assert!(!store.set_calendar_hidden(work, true).unwrap());
    }
    let store = Store::open(&path).unwrap();
    let work = store.all_calendars().unwrap()[0].id;
    assert!(store.all_calendars().unwrap()[0].hidden);

    assert!(store.set_calendar_hidden(work, false).unwrap());
    assert!(!store.all_calendars().unwrap()[0].hidden);
}

#[test]
fn a_default_calendar_survives_reopening_and_its_removal_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    {
        let store = Store::open(&path).unwrap();
        let work = calendar(&store);
        assert!(store.all_calendars().unwrap().iter().all(|c| !c.is_default));

        assert!(store.set_calendar_default(work).unwrap());
        assert!(!store.set_calendar_default(work).unwrap());
    }
    let mut store = Store::open(&path).unwrap();
    let work = store.all_calendars().unwrap()[0].id;
    assert!(store.all_calendars().unwrap()[0].is_default);

    // Removing the Calendar (once gone) cascades the preference away.
    store.mark_calendar_gone(work).unwrap();
    assert!(store.remove_gone_calendar(work).unwrap());
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "you".into(),
            email_address: "Home".into(),
        })
        .unwrap();
    let home = store.add_calendar(account, "/home/", "Home").unwrap();
    let calendars = store.all_calendars().unwrap();
    assert_eq!(calendars.len(), 1);
    assert_eq!(calendars[0].id, home);
    assert!(!calendars[0].is_default);
}

#[test]
fn colour_assignment_reuses_a_freed_colour_and_cycles_when_the_palette_is_exhausted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            email_address: "Work".into(),
        })
        .unwrap();
    let colors = || {
        store
            .all_calendars()
            .unwrap()
            .iter()
            .map(|c| c.color.clone())
            .collect::<Vec<_>>()
    };
    let first = store.add_calendar(account, "/0/", "Calendar").unwrap();
    store.add_calendar(account, "/1/", "Calendar").unwrap();
    // Recolouring the first Calendar frees its colour for the next insert.
    store.set_calendar_color(first, "#d63f8c").unwrap();
    store.add_calendar(account, "/2/", "Calendar").unwrap();
    assert_eq!(colors()[2], "#6e56cf");
    // Fill the remaining palette colours, then the next Calendar cycles
    // back to the first colour.
    for i in 3..7 {
        store
            .add_calendar(account, &format!("/{i}/"), "Calendar")
            .unwrap();
    }
    store.add_calendar(account, "/7/", "Calendar").unwrap();
    assert_eq!(colors()[7], "#6e56cf");
}

/// The names of the files in `dir`, sorted.
fn files_in(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_fresh_store_is_created_at_version_6_without_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    drop(Store::open(&path).unwrap());
    assert_eq!(files_in(dir.path()), ["tca.db"]);

    let conn = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 6);
    // Each table's columns, with their defaults.
    let expected = [
        (
            "absences",
            "id date_since date_until type status half_day count_hours sick_note note \
             public_note count_days",
        ),
        (
            "accounts",
            "id base_url username email_address needs_login=0 user_addresses='[]' \
             scheduling_available=0 schedule_status_written scheduling_probed=0 outbox_url \
             alias_addresses='[]'",
        ),
        (
            "calendar_sync",
            "calendar_id sync_token ctag last_reconcile feed_etag feed_last_modified \
             last_refresh last_error",
        ),
        (
            "calendars",
            "id account_id subscription_url subscription_kind href display_name gone=0 \
             read_only=0 color='' hidden=0 disabled=0 display_name_override \
             default_reminder calendar_reminder_timed calendar_reminder_all_day \
             source_reminders_silenced=0 contacts_filled=0",
        ),
        ("category_colors", "name color"),
        ("default_calendar", "singleton calendar_id"),
        ("forgotten_contacts", "calendar_id address"),
        ("language", "singleton preference"),
        (
            "last_used_choice",
            "singleton customer_id customer project_id project subproject_id subproject \
             service_id service billable user_id",
        ),
        (
            "learned_contact_edits",
            "calendar_id learned_address address name",
        ),
        (
            "learned_contacts",
            "calendar_id address name first_at reached_at last_at \
             named_first_at named_reached_at named_last_at",
        ),
        ("nonbusiness_days", "id evaluated_date name half_day"),
        (
            "pending_changes",
            "seq calendar_id href recurrence_id kind intent state='pending' conflict_reason \
             attempts=0 next_attempt_at notice_dismissed=0 revision=0 \
             push_claimed_at_ms replaced reverses",
        ),
        (
            "reminder_actions",
            "calendar_id uid recurrence_id='' trigger_at action snooze_until fired_at",
        ),
        (
            "reminder_firings",
            "calendar_id href uid recurrence_id trigger_at start_at end_at title location \
             cancelled trigger_wall=0 span_wall=0",
        ),
        ("reminder_projection_state", "singleton built_at"),
        ("reminder_sound", "singleton enabled"),
        (
            "resources",
            "calendar_id href uid etag raw deleted_at origin='server' version=0 \
             span_known=0 span_first span_last reminder_known=0 reminder_has_alarms=0 \
             reminder_pending last_seen_raw",
        ),
        (
            "target_hours",
            "id user_id date_since date_until monthly_target monday tuesday wednesday \
             thursday friday saturday sunday",
        ),
        (
            "time_customer_booking_preferences",
            "user_id customer_id customer project_default_set=0 project_id project \
             service_id service hidden_from_picker=0",
        ),
        (
            "time_customer_colors",
            "customer_id customer clockodo_color override_color",
        ),
        (
            "time_entries",
            "id since until customer project service text billable customer_id project_id \
             subproject_id service_id",
        ),
        (
            "time_tracker",
            "id email user_id user_name needs_login=0 edit_lock edit_lock_dyn",
        ),
        (
            "tracking_mappings",
            "user_id category customer_id customer project_id project subproject_id \
             subproject service_id service billable",
        ),
    ];
    let mut tables = conn
        .prepare(
            "SELECT name FROM sqlite_schema
              WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .unwrap();
    let tables: Vec<String> = tables
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(tables, expected.map(|(table, _)| table));
    for (table, columns) in expected {
        let mut info = conn
            .prepare("SELECT name, dflt_value FROM pragma_table_info(?1)")
            .unwrap();
        let found: Vec<String> = info
            .query_map([table], |row| {
                let name: String = row.get(0)?;
                let default: Option<String> = row.get(1)?;
                Ok(default.map_or(name.clone(), |default| format!("{name}={default}")))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(found.join(" "), columns, "{table}");
    }
}

#[test]
fn an_account_from_version_2_is_kept_and_has_no_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(include_str!("../src/store/baseline.sql"))
        .unwrap();
    conn.execute_batch(include_str!("../src/store/learned_contacts.sql"))
        .unwrap();
    conn.execute_batch(
        "INSERT INTO accounts (base_url, username, email_address, user_addresses)
         VALUES ('https://dav.example.org/', 'me', 'me@example.org',
                 '[\"mailto:me@example.org\"]');
         PRAGMA user_version = 2;",
    )
    .unwrap();
    drop(conn);

    let accounts = Store::open(&path).unwrap().accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(
        accounts[0].account,
        NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            email_address: "me@example.org".into(),
        }
    );
    assert_eq!(accounts[0].user_addresses, ["mailto:me@example.org"]);
    assert_eq!(accounts[0].alias_addresses, Vec::<String>::new());
}

#[test]
fn a_store_from_a_development_build_is_refused_and_left_alone() {
    // Development builds counted up to 44 before the first release restarted
    // the numbering; 12 is one from along the way.
    for version in [12, 44] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TABLE accounts (id INTEGER PRIMARY KEY, label TEXT NOT NULL);
                 INSERT INTO accounts (label) VALUES ('me@example.org');
                 PRAGMA user_version = {version};"
            ))
            .unwrap();
        let before = fs::read(&path).unwrap();
        let err = Store::open(&path)
            .err()
            .expect("a development store must be refused");
        assert!(
            matches!(err, OpenError::NewerSchema { found, supported: 6 } if found == version),
            "{err}"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(files_in(dir.path()), ["tca.db"]);
    }
}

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
        email_address: "Work".into(),
    }
}

#[test]
fn an_account_is_saved_with_its_calendars_and_found_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
    let id = store
        .add_account_with_calendars(
            &work_account(),
            &[
                ("/dav/me/work/", "Work", false),
                ("/dav/me/home/", "Home", true),
            ],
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
    let read_only: Vec<bool> = store
        .calendars(id)
        .unwrap()
        .iter()
        .map(|calendar| calendar.read_only)
        .collect();
    assert_eq!(read_only, [false, true]);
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

#[test]
fn calendars_lists_the_calendars_of_one_account_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            email_address: "Work".into(),
        })
        .unwrap();
    assert!(store.calendars(account).unwrap().is_empty());

    let id = store
        .add_calendar(account, "/dav/calendars/me/work/", "Work")
        .unwrap();
    let other = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "you".into(),
            email_address: "Home".into(),
        })
        .unwrap();
    store
        .add_calendar(other, "/dav/calendars/you/home/", "Home")
        .unwrap();

    assert_eq!(
        store.calendars(account).unwrap(),
        [StoredCalendar {
            id,
            account: Some(account),
            subscription: None,
            href: "/dav/calendars/me/work/".into(),
            display_name: "Work".into(),
            gone: false,
            read_only: false,
            color: "#6e56cf".into(),
            hidden: false,
            disabled: false,
            display_name_override: None,
            default_reminder: None,
            calendar_reminder: tca_core::ical::CalendarReminder::default(),
            is_default: false,
        }]
    );
}

#[test]
fn a_default_reminder_round_trips_and_reports_whether_it_changed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let calendar = calendar(&store);
    assert_eq!(
        store.calendar(calendar).unwrap().unwrap().default_reminder,
        None
    );

    assert!(
        store
            .set_calendar_default_reminder(calendar, Some(15))
            .unwrap()
    );
    assert_eq!(
        store.calendar(calendar).unwrap().unwrap().default_reminder,
        Some(15)
    );
    // The same value again changes nothing.
    assert!(
        !store
            .set_calendar_default_reminder(calendar, Some(15))
            .unwrap()
    );
    assert!(
        store
            .set_calendar_default_reminder(calendar, Some(-30))
            .unwrap()
    );
    assert_eq!(
        store.all_calendars().unwrap()[0].default_reminder,
        Some(-30)
    );

    assert!(store.set_calendar_default_reminder(calendar, None).unwrap());
    assert_eq!(store.all_calendars().unwrap()[0].default_reminder, None);
    assert!(!store.set_calendar_default_reminder(calendar, None).unwrap());
}

#[test]
fn refresh_calendar_renames_adds_and_removes_by_href_without_reusing_ids() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            email_address: "Work".into(),
        })
        .unwrap();
    let work = store.add_calendar(account, "/work/", "Old name").unwrap();

    store
        .refresh_calendar(account, "/work/", "Renamed", false)
        .unwrap();
    let renamed = store.calendars(account).unwrap().remove(0);
    assert_eq!(renamed.id, work);
    assert_eq!(renamed.display_name, "Renamed");

    store
        .refresh_calendar(account, "/personal/", "Personal", true)
        .unwrap();
    let calendars = store.calendars(account).unwrap();
    assert_eq!(calendars.len(), 2);
    assert!(
        calendars
            .iter()
            .any(|calendar| calendar.href == "/personal/" && calendar.read_only),
        "a new Calendar keeps the read-only state it was discovered with"
    );
    store
        .refresh_calendar(account, "/work/", "Renamed", true)
        .unwrap();
    assert!(store.calendar(work).unwrap().unwrap().read_only);
    store
        .refresh_calendar(account, "/work/", "Renamed", false)
        .unwrap();
    assert!(!store.calendar(work).unwrap().unwrap().read_only);

    store.mark_calendar_gone(work).unwrap();
    store
        .refresh_calendar(account, "/work/", "Renamed again", false)
        .unwrap();
    let revived = store.calendars(account).unwrap().remove(0);
    assert_eq!(revived.id, work);
    assert_eq!(revived.display_name, "Renamed again");
    assert!(!revived.gone, "a reappearing href revives the Calendar");

    store.mark_calendar_gone(work).unwrap();
    store
        .refresh_calendar(account, "/work/", "Renamed again", false)
        .unwrap();
    assert!(
        !store.calendars(account).unwrap()[0].gone,
        "an unchanged reappearing href also revives the Calendar"
    );
}

#[test]
fn a_gone_calendar_keeps_pending_work_as_a_calendar_gone_conflict_until_removed() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            email_address: "Work".into(),
        })
        .unwrap();
    let calendar = store.add_calendar(account, "/work/", "Work").unwrap();
    store
        .record_server_copy(calendar, "/work/a.ics", Some("\"1\""), STANDUP.as_bytes())
        .unwrap();
    let change_id = store
        .queue_change(
            &Target {
                calendar,
                href: "/work/a.ics".into(),
                recurrence_id: String::new(),
            },
            "retitle",
            &json!({"v": 1}),
        )
        .unwrap();

    store.mark_calendar_gone(calendar).unwrap();
    let calendar_row = store.calendars(account).unwrap().remove(0);
    assert!(calendar_row.gone);
    let change = &store.pending_changes().unwrap()[0];
    assert!(matches!(
        &change.state,
        ChangeState::Conflict(reason) if reason == "calendar-gone"
    ));

    assert!(
        !store.remove_gone_calendar(calendar).unwrap(),
        "a gone Calendar with a Conflict must remain until its work is resolved"
    );
    assert_eq!(store.calendars(account).unwrap().len(), 1);
    assert_eq!(store.pending_changes().unwrap().len(), 1);

    store.remove_change(change_id).unwrap();
    assert!(store.remove_gone_calendar(calendar).unwrap());
    assert!(store.calendars(account).unwrap().is_empty());
    assert!(store.pending_changes().unwrap().is_empty());
}

#[test]
fn removing_a_gone_calendar_refuses_pending_changes_too() {
    let (_dir, mut store, calendar) = store_with_standup();
    store.mark_calendar_gone(calendar).unwrap();
    store
        .queue_change(
            &Target {
                calendar,
                href: STANDUP_HREF.into(),
                recurrence_id: String::new(),
            },
            "retitle",
            &json!({"v": 1}),
        )
        .unwrap();

    assert!(!store.remove_gone_calendar(calendar).unwrap());
    assert!(store.is_calendar_gone(calendar).unwrap());
    assert_eq!(store.pending_changes().unwrap().len(), 1);
}

#[test]
fn marking_a_calendar_gone_preserves_reverted_notices() {
    let (_dir, mut store, calendar) = store_with_standup();
    store
        .queue_change(
            &Target {
                calendar,
                href: STANDUP_HREF.into(),
                recurrence_id: String::new(),
            },
            "retitle",
            &json!({"v": 1}),
        )
        .unwrap();
    let change = store.pending_changes().unwrap()[0].id;
    store.mark_reverted(change).unwrap();

    store.mark_calendar_gone(calendar).unwrap();

    assert!(matches!(
        store.pending_changes().unwrap()[0].state,
        ChangeState::Reverted
    ));
}

#[test]
fn sync_state_starts_empty_round_trips_and_survives_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    let cal = {
        let store = Store::open(&path).unwrap();
        let cal = calendar(&store);
        assert_eq!(store.sync_state(cal).unwrap(), SyncState::default());

        let state = SyncState {
            sync_token: Some("https://dav.example.org/sync/42".into()),
            ctag: Some("\"42\"".into()),
            last_reconcile: Some("2026-12-14T00:00:00Z".parse().unwrap()),
        };
        store.set_sync_state(cal, &state).unwrap();
        assert_eq!(store.sync_state(cal).unwrap(), state);
        cal
    };
    let store = Store::open(&path).unwrap();
    let state = store.sync_state(cal).unwrap();
    assert_eq!(
        state.sync_token.as_deref(),
        Some("https://dav.example.org/sync/42")
    );
    assert_eq!(state.ctag.as_deref(), Some("\"42\""));
    assert_eq!(
        state.last_reconcile.map(|ts| ts.to_string()).as_deref(),
        Some("2026-12-14T00:00:00Z")
    );
}

#[test]
fn removing_an_account_drops_its_calendars_and_their_sync_state() {
    let (_dir, mut store, cal) = store_with_standup();
    store
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok".into()),
                ctag: Some("ctag".into()),
                last_reconcile: None,
            },
        )
        .unwrap();
    let account = &store.accounts().unwrap()[0];
    store.remove_account(account.id).unwrap();
    assert!(store.accounts().unwrap().is_empty());
    // The calendar is gone with the account, and its sync state with it.
    assert_eq!(store.sync_state(cal).unwrap(), SyncState::default());
}

/// What the store takes on disk: the file's length, its WAL's, and how many
/// of its pages are free.
fn footprint(path: &Path) -> (u64, u64, i64) {
    let wal = path.with_extension("db-wal");
    let conn = rusqlite::Connection::open(path).unwrap();
    let free = conn
        .query_row("PRAGMA freelist_count", [], |row| row.get(0))
        .unwrap();
    (
        fs::metadata(path).unwrap().len(),
        fs::metadata(wal).map_or(0, |found| found.len()),
        free,
    )
}

/// How long the file of a store holding nothing is, made in `dir`.
fn fresh_size(dir: &Path) -> u64 {
    let path = dir.join("fresh.db");
    drop(Store::open(&path).unwrap());
    footprint(&path).0
}

/// Fills `cal` with 300 Events of some 4 KB each: over a megabyte.
fn fill(store: &Store, cal: CalendarId) {
    let notes = format!("SUMMARY:Bulk\r\nDESCRIPTION:{}", "x".repeat(4000));
    for n in 0..300 {
        let raw = STANDUP
            .replace("standup@tca", &format!("bulk-{n}@tca"))
            .replace("SUMMARY:Standup", &notes);
        store
            .record_server_copy(
                cal,
                &format!("/dav/bulk/{n}.ics"),
                Some("\"1\""),
                raw.as_bytes(),
            )
            .unwrap();
    }
}

#[test]
fn removing_an_account_gives_its_disk_space_back_and_keeps_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    let mut store = Store::open(&path).unwrap();
    let bulky = calendar(&store);
    let kept = calendar(&store);
    store
        .record_server_copy(kept, STANDUP_HREF, Some("\"1\""), STANDUP.as_bytes())
        .unwrap();
    fill(&store, bulky);
    let account = store.accounts().unwrap()[0].id;

    store.remove_account(account).unwrap();

    // Read while the store is still open: no restart is needed.
    let (file, wal, free) = footprint(&path);
    let start = fresh_size(dir.path());
    assert!(file <= start + 16_384, "{file} bytes, {start} when fresh");
    assert_eq!((wal, free), (0, 0));

    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.accounts().unwrap().len(), 1);
    assert_eq!(summaries(&store), ["Standup"]);
}

#[test]
fn removing_the_only_account_returns_the_store_to_its_starting_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    let mut store = Store::open(&path).unwrap();
    let cal = calendar(&store);
    fill(&store, cal);
    let account = store.accounts().unwrap()[0].id;

    store.remove_account(account).unwrap();

    let (file, wal, free) = footprint(&path);
    let start = fresh_size(dir.path());
    assert!(file <= start + 16_384, "{file} bytes, {start} when fresh");
    assert_eq!((wal, free), (0, 0));
}

#[test]
fn resource_etags_lists_every_live_resource_of_one_calendar() {
    let (_dir, mut store, cal) = store_with_standup();
    assert_eq!(
        store.resource_etags(cal).unwrap(),
        [(STANDUP_HREF.to_owned(), Some("\"1\"".to_owned()))]
    );
    // A Pending change owns the resource, so its deletion tombstones the
    // row instead of purging it: the tombstone stays readable but out of
    // the listing.
    store
        .queue_change(
            &Target {
                calendar: cal,
                href: STANDUP_HREF.into(),
                recurrence_id: String::new(),
            },
            "retitle",
            &json!({"v": 1}),
        )
        .unwrap();
    store.record_server_deletion(cal, STANDUP_HREF).unwrap();
    assert!(
        store
            .server_copy(cal, STANDUP_HREF)
            .unwrap()
            .unwrap()
            .deleted
    );
    assert!(store.resource_etags(cal).unwrap().is_empty());
}

#[test]
fn a_sync_checkpoint_save_happens_only_when_the_checkpoint_stands_still() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let cal = calendar(&store);

    let state = SyncState {
        sync_token: Some("tok1".into()),
        ctag: Some("\"1\"".into()),
        last_reconcile: Some("2026-12-14T00:00:00Z".parse().unwrap()),
    };
    store.set_sync_state(cal, &state).unwrap();

    // The checkpoint moved on since this run read the default: its save is
    // dropped, and the newer checkpoint stands.
    let stale = store
        .set_sync_state_if(
            cal,
            &SyncState::default(),
            &SyncState {
                sync_token: Some("older".into()),
                ..SyncState::default()
            },
        )
        .unwrap();
    assert!(!stale, "an outdated expectation saves nothing");
    assert_eq!(store.sync_state(cal).unwrap(), state);

    // The checkpoint is still the one this run started from: its save lands.
    let current = store
        .set_sync_state_if(
            cal,
            &state,
            &SyncState {
                sync_token: Some("tok2".into()),
                ctag: Some("\"2\"".into()),
                last_reconcile: Some("2026-12-15T00:00:00Z".parse().unwrap()),
            },
        )
        .unwrap();
    assert!(current, "an unchanged expectation saves");
    assert_eq!(
        store.sync_state(cal).unwrap().sync_token.as_deref(),
        Some("tok2")
    );
}

/// A retry or claim time that can't be read must not pass for "none": the
/// change would be sent at once, or twice.
#[test]
fn a_pending_change_with_a_damaged_time_is_an_error_not_a_change_without_one() {
    for column in ["next_attempt_at", "push_claimed_at_ms"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let store = Store::open(&path).unwrap();
        let target = Target {
            calendar: calendar(&store),
            href: "/dav/calendars/me/work/standup.ics".into(),
            recurrence_id: String::new(),
        };
        store
            .record_server_copy(
                target.calendar,
                &target.href,
                Some("\"1\""),
                STANDUP.as_bytes(),
            )
            .unwrap();
        store
            .queue_change(&target, "retitle", &json!({"v": 1}))
            .unwrap();
        assert_eq!(store.pending_changes().unwrap().len(), 1);

        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                &format!("UPDATE pending_changes SET {column} = {}", i64::MAX),
                [],
            )
            .unwrap();
        assert!(store.pending_changes().is_err(), "{column}");
    }
}

#[test]
fn a_local_compose_cannot_overwrite_or_remove_server_rows() {
    use tca_core::store::StoreError;

    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
    let cal = calendar(&store);
    store
        .record_server_copy(cal, "/cal/server.ics", Some("\"1\""), STANDUP.as_bytes())
        .unwrap();

    let err = store
        .record_local_copy(cal, "/cal/server.ics", STANDUP.as_bytes())
        .unwrap_err();
    assert!(matches!(err, StoreError::NotALocalRow(_)), "{err:?}");
    let err = store.remove_resource(cal, "/cal/server.ics").unwrap_err();
    assert!(matches!(err, StoreError::NotALocalRow(_)), "{err:?}");
    let err = store.remove_resource(cal, "/cal/missing.ics").unwrap_err();
    assert!(matches!(err, StoreError::NotALocalRow(_)), "{err:?}");

    // A purely local row may be recomposed and removed.
    store
        .record_local_copy(cal, "/cal/local.ics", STANDUP.as_bytes())
        .unwrap();
    store
        .record_local_copy(cal, "/cal/local.ics", STANDUP.as_bytes())
        .unwrap();
    assert!(
        store
            .server_copy(cal, "/cal/local.ics")
            .unwrap()
            .unwrap()
            .local
    );
    store.remove_resource(cal, "/cal/local.ics").unwrap();
    assert!(store.server_copy(cal, "/cal/local.ics").unwrap().is_none());
}

#[test]
fn feed_snapshots_only_apply_to_feed_subscriptions_and_round_trip_validators() {
    use tca_core::store::{FeedValidators, SubscriptionKind};

    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account_calendar = calendar(&store);
    assert_eq!(
        store.feed_validators(account_calendar).unwrap(),
        FeedValidators::default()
    );
    let validators = FeedValidators {
        etag: Some("\"v1\"".into()),
        last_modified: Some("Mon, 14 Dec 2026 10:00:00 GMT".into()),
    };
    let resources = vec![(
        "feed/a.ics".to_owned(),
        "a@tca".to_owned(),
        STANDUP.as_bytes().to_vec(),
    )];
    assert_eq!(
        store
            .apply_feed_snapshot(
                account_calendar,
                &resources,
                true,
                &validators,
                Some("Days")
            )
            .unwrap(),
        (0, 0),
        "an account Calendar is no feed"
    );

    let url = "https://example.org/holidays.ics";
    let feed = store
        .add_subscription(url, SubscriptionKind::Feed, "Holidays", None)
        .unwrap()
        .unwrap();
    assert_eq!(store.subscription_calendar(url).unwrap(), Some(feed));
    assert_eq!(
        store
            .add_subscription(url, SubscriptionKind::Feed, "Again", None)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .apply_feed_snapshot(feed, &resources, true, &validators, Some("Days"))
            .unwrap(),
        (1, 0)
    );
    assert_eq!(store.feed_validators(feed).unwrap(), validators);
    assert_eq!(
        store
            .apply_feed_snapshot(feed, &[], true, &FeedValidators::default(), None)
            .unwrap(),
        (0, 1)
    );
    assert_eq!(
        store.feed_validators(feed).unwrap(),
        FeedValidators::default()
    );
}

#[test]
fn pushing_claims_changes_once_durably_and_reports_busy_or_gone() {
    use tca_core::pending;
    use tca_core::store::PushClaim;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    let mut store = Store::open(&path).unwrap();
    let cal = calendar(&store);
    let change =
        pending::queue_create(&mut store, cal, "/cal/new.ics", STANDUP.as_bytes()).unwrap();

    assert_eq!(store.begin_push(change).unwrap(), PushClaim::Claimed);
    assert_eq!(store.begin_push(change).unwrap(), PushClaim::Busy);
    drop(store);

    // A fresh Store inherits the durable claim and must not clear it.
    let store = Store::open(&path).unwrap();
    assert_eq!(store.begin_push(change).unwrap(), PushClaim::Claimed);
    assert!(store.is_in_flight(change));
    store.end_push(change).unwrap();
    assert!(!store.is_in_flight(change));

    // A change no longer pending is gone.
    let revision = store
        .pending_changes()
        .unwrap()
        .into_iter()
        .find(|one| one.id == change)
        .unwrap()
        .revision;
    assert!(
        store
            .mark_conflict_at_revision(change, revision, "rejected-409")
            .unwrap()
    );
    assert_eq!(store.begin_push(change).unwrap(), PushClaim::Gone);
}
