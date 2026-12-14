// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Pending changes (ADR 0005, issue #33): the local half — queueing,
//! amending, the read overlay and the resolutions — through the public API
//! only. The replay onto the server is `sync.rs`'s half.

use std::ops::Range;

use jiff::{Timestamp, tz::TimeZone};
use serde_json::json;
use tca_core::{
    ical::{EventResource, When},
    pending,
    store::{CalendarId, ChangeState, NewAccount, Store, StoredOccurrence, Target},
};

const STANDUP_HREF: &str = "/dav/calendars/me/work/standup.ics";
const SERIES_HREF: &str = "/dav/calendars/me/work/series.ics";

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

/// A weekly Series with an Override and an exclusion: Jan 5 and 26 and Feb 2
/// and 9 at 09:00, Jan 12 moved to 10:30, Jan 19 excluded, ending after six
/// generated Occurrences.
const SERIES: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:series@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20270105T090000Z\r\n\
DTEND:20270105T093000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=6\r\n\
EXDATE:20270119T090000Z\r\n\
SUMMARY:Weekly\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:series@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20270112T090000Z\r\n\
DTSTART:20270112T103000Z\r\n\
DTEND:20270112T110000Z\r\n\
SUMMARY:Weekly\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

fn store_with(raw: &[u8], href: &str) -> (tempfile::TempDir, Store, CalendarId) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            label: "Work".into(),
        })
        .unwrap();
    let cal = store
        .add_calendar(account, "/dav/calendars/me/work/", "Work")
        .unwrap();
    store
        .record_server_copy(cal, href, Some("\"1\""), raw)
        .unwrap();
    (dir, store, cal)
}

fn target(cal: CalendarId, href: &str) -> Target {
    Target {
        calendar: cal,
        href: href.into(),
        recurrence_id: String::new(),
    }
}

fn ts(at: &str) -> Timestamp {
    at.parse().unwrap()
}

fn window() -> Range<Timestamp> {
    ts("2026-12-01T00:00Z")..ts("2027-03-01T00:00Z")
}

/// Every Occurrence the view shows, as `summary @ start [pending, conflict]`.
fn view(store: &Store) -> Vec<String> {
    store
        .occurrences(window(), &TimeZone::UTC)
        .unwrap()
        .into_iter()
        .map(|stored| {
            let start = match stored.occurrence.when {
                When::Timed { start, .. } => start.strftime("%m-%d %H:%M").to_string(),
                When::AllDay { .. } => "all-day".into(),
            };
            format!(
                "{} @ {} [{}, {}]",
                stored.occurrence.summary, start, stored.pending, stored.conflict
            )
        })
        .collect()
}

fn one_off(cal: CalendarId, summary: &str, pending: bool, conflict: bool) -> StoredOccurrence {
    StoredOccurrence {
        calendar: cal,
        href: STANDUP_HREF.into(),
        occurrence: tca_core::ical::Occurrence {
            when: When::Timed {
                start: ts("2026-12-14T09:00Z"),
                end: ts("2026-12-14T09:15Z"),
            },
            summary: summary.into(),
            overridden: false,
        },
        pending,
        conflict,
    }
}

#[test]
fn a_pending_retitle_shows_in_the_local_view_with_a_pending_flag() {
    let (_dir, store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let change = pending::queue_retitle(&store, &target(cal, STANDUP_HREF), "Daily").unwrap();

    assert_eq!(
        store.occurrences(window(), &TimeZone::UTC).unwrap(),
        vec![one_off(cal, "Daily", true, false)]
    );
    let changes = store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].id, change);
    assert_eq!(changes[0].kind, "retitle");
    assert_eq!(changes[0].intent, json!({"v": 1, "summary": "Daily"}));
    assert_eq!(changes[0].state, ChangeState::Pending);
    assert_eq!(changes[0].attempts, 0);
    assert_eq!(changes[0].next_attempt_at, None);
}

#[test]
fn a_conflicted_change_keeps_showing_until_it_is_reverted_or_discarded() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let target = target(cal, STANDUP_HREF);
    let change = pending::queue_retitle(&store, &target, "Daily").unwrap();

    // A Conflict still shows the user's change — it waits for them, and the
    // "!" reads it — while the server copy stays untouched underneath.
    store.mark_conflict(change, pending::EVENT_GONE).unwrap();
    assert_eq!(
        store.occurrences(window(), &TimeZone::UTC).unwrap(),
        vec![one_off(cal, "Daily", false, true)]
    );
    assert_eq!(
        store.pending_changes().unwrap()[0].state,
        ChangeState::Conflict(pending::EVENT_GONE.into())
    );

    // A reverted change stands as the server copy again.
    store.mark_reverted(change).unwrap();
    assert_eq!(
        store.occurrences(window(), &TimeZone::UTC).unwrap(),
        vec![one_off(cal, "Standup", false, false)]
    );

    // Discarding the change drops it and the view with it.
    pending::discard_change(&mut store, change).unwrap();
    assert_eq!(
        store.occurrences(window(), &TimeZone::UTC).unwrap(),
        vec![one_off(cal, "Standup", false, false)]
    );
    assert!(store.pending_changes().unwrap().is_empty());
}

#[test]
fn an_offline_reply_amends_the_one_pending_intent() {
    let invitation = STANDUP
        .replace("standup@tca", "invite@tca")
        .replace("Standup", "Invitation");
    let (_dir, store, cal) = store_with(invitation.as_bytes(), STANDUP_HREF);
    let target = target(cal, STANDUP_HREF);

    let first = pending::queue_reply(&store, &target, "mailto:me@example.com", "ACCEPTED").unwrap();
    let amended =
        pending::queue_reply(&store, &target, "mailto:me@example.com", "TENTATIVE").unwrap();

    assert_eq!(
        first, amended,
        "an amended Reply keeps its place in the order"
    );
    let changes = store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "reply");
    assert_eq!(
        changes[0].intent,
        json!({"v": 1, "attendee": "mailto:me@example.com", "partstat": "TENTATIVE"})
    );

    // Another kind of change on the same Event queues behind, never amends.
    let retitle = pending::queue_retitle(&store, &target, "Invited!").unwrap();
    assert_ne!(retitle, amended);
    assert_eq!(store.pending_changes().unwrap().len(), 2);
}

#[test]
fn a_local_delete_hides_the_event_and_discarding_drops_the_tombstone() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let change = pending::queue_delete(&mut store, &target(cal, STANDUP_HREF)).unwrap();

    assert!(
        store
            .occurrences(window(), &TimeZone::UTC)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.pending_changes().unwrap()[0].kind, "delete");

    // The tombstone lingers while the change owns it.
    assert!(
        store
            .server_copy(cal, STANDUP_HREF)
            .unwrap()
            .unwrap()
            .deleted
    );

    // Discarding an own delete brings the server copy back at once.
    pending::discard_change(&mut store, change).unwrap();
    assert!(
        !store
            .server_copy(cal, STANDUP_HREF)
            .unwrap()
            .unwrap()
            .deleted
    );
    assert_eq!(
        store.occurrences(window(), &TimeZone::UTC).unwrap().len(),
        1
    );
    assert!(store.pending_changes().unwrap().is_empty());
}

#[test]
fn a_split_shows_both_series_in_the_local_view_before_any_push() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
    )
    .unwrap();

    // The old Series is truncated in the view, the new one is a local row,
    // and nothing has touched the server copy's bytes.
    assert_eq!(
        view(&store),
        [
            "Weekly @ 01-05 09:00 [true, false]",
            "Weekly @ 01-12 10:30 [true, false]",
            "Weekly @ 01-26 09:00 [true, false]",
            "Weekly @ 02-02 09:00 [true, false]",
            "Weekly @ 02-09 09:00 [true, false]",
            "Weekly @ 02-16 09:00 [true, false]",
        ]
    );
    let tail = store
        .server_copy(cal, "/dav/calendars/me/work/tail.ics")
        .unwrap()
        .unwrap();
    assert_eq!(tail.etag, None, "a locally composed row waits for its PUT");
    assert_eq!(EventResource::parse(&tail.raw).unwrap().uid(), "tail@tca");
    assert_eq!(
        store.server_copy(cal, SERIES_HREF).unwrap().unwrap().raw,
        SERIES.as_bytes()
    );

    let changes = store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].id, change);
    assert_eq!(changes[0].kind, "split");
    assert_eq!(
        changes[0].intent,
        json!({
            "v": 1,
            "at": "20270126T090000",
            "uid": "tail@tca",
            "href": "/dav/calendars/me/work/tail.ics"
        })
    );
}

#[test]
fn a_locally_created_event_is_a_local_row_and_discarding_removes_it() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let created = STANDUP.replace("standup@tca", "fresh@tca");
    let href = "/dav/calendars/me/work/fresh.ics";
    let change = pending::queue_create(&mut store, cal, href, created.as_bytes()).unwrap();

    let found = store.server_copy(cal, href).unwrap().unwrap();
    assert_eq!(found.etag, None);
    assert_eq!(
        store.occurrences(window(), &TimeZone::UTC).unwrap().len(),
        2,
        "the Standup and the created Event both show"
    );
    assert_eq!(store.pending_changes().unwrap()[0].kind, "create");

    // Undo while pending removes the local row whole: nothing ever reached
    // the server, so nothing has to be undone there.
    pending::discard_change(&mut store, change).unwrap();
    assert!(store.server_copy(cal, href).unwrap().is_none());
    assert!(store.pending_changes().unwrap().is_empty());
    assert_eq!(
        store.occurrences(window(), &TimeZone::UTC).unwrap().len(),
        1
    );
}

#[test]
fn a_conflicts_bytes_are_the_users_version_for_copy_as_ics() {
    let (_dir, store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let change = pending::queue_retitle(&store, &target(cal, STANDUP_HREF), "Daily").unwrap();
    let bytes = pending::change_bytes(&store, change).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("SUMMARY:Daily"), "{text}");
    assert!(text.contains("UID:standup@tca"), "{text}");
}

#[test]
fn a_local_compose_cannot_overwrite_a_server_confirmed_row() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    // The href already carries the server's copy: composing over it would
    // overwrite canonical raw (ADR 0006).
    assert!(matches!(
        pending::queue_create(&mut store, cal, STANDUP_HREF, STANDUP.as_bytes()),
        Err(pending::PendingError::Store(
            tca_core::store::StoreError::NotALocalRow(_)
        ))
    ));
}
