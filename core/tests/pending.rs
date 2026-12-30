// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Pending changes (ADR 0005, issue #33): the local half — queueing,
//! amending, the read overlay and the resolutions — through the public API
//! only. The replay onto the server is `sync.rs`'s half.

use std::ops::Range;

use jiff::{Timestamp, tz::TimeZone};
use serde_json::json;
use tca_core::{
    ical::{EventResource, SplitError, When},
    pending,
    store::{CalendarId, ChangeId, ChangeState, NewAccount, Store, StoredOccurrence, Target},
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
            email_address: "Work".into(),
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

/// Another Calendar in the same Account as [`store_with`]'s.
fn add_other_calendar(store: &Store) -> CalendarId {
    let account = store.accounts().unwrap()[0].id;
    store
        .add_calendar(account, "/dav/calendars/me/other/", "Other")
        .unwrap()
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

    let first = pending::queue_reply(
        &store,
        &target,
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();
    let amended = pending::queue_reply(
        &store,
        &target,
        "invite@tca",
        "mailto:me@example.com",
        "TENTATIVE",
    )
    .unwrap();

    assert_eq!(
        first, amended,
        "an amended Reply keeps its place in the order"
    );
    let changes = store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "reply");
    assert_eq!(
        changes[0].intent,
        json!({"v": 1, "attendee": "mailto:me@example.com", "partstat": "TENTATIVE", "recurrence_id": "", "uid": "invite@tca"})
    );

    // Another kind of change on the same Event queues behind, never amends.
    let retitle = pending::queue_retitle(&store, &target, "Invited!").unwrap();
    assert_ne!(retitle, amended);
    assert_eq!(store.pending_changes().unwrap().len(), 2);
}

#[test]
fn a_local_delete_hides_the_event_and_discarding_drops_the_tombstone() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let change = pending::queue_delete(&mut store, &target(cal, STANDUP_HREF), false)
        .unwrap()
        .unwrap();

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
        None,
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
            "href": "/dav/calendars/me/work/tail.ics",
            "phase": "none"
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

    // Discard while pending removes the local row whole: nothing ever
    // reached the server, so there is nothing to cancel there.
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
fn a_conflicted_splits_bytes_are_the_tail_not_the_truncated_head() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();
    store.mark_conflict(change, "the Series changed").unwrap();

    let tail = store
        .server_copy(cal, "/dav/calendars/me/work/tail.ics")
        .unwrap()
        .unwrap();
    let bytes = pending::change_bytes(&store, change).unwrap();
    assert_eq!(bytes, tail.raw, "the tail, not the truncated head");
    assert_eq!(EventResource::parse(&bytes).unwrap().uid(), "tail@tca");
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

#[test]
fn a_split_whose_cut_left_the_series_does_not_truncate_the_local_view() {
    // The server excluded the cut Occurrence but later ones stand: the
    // Split cannot apply, and the view must keep showing them instead of
    // silently truncating everything from the missing cut on.
    let excluded = SERIES.replace(
        "EXDATE:20270119T090000Z",
        "EXDATE:20270119T090000Z,20270126T090000Z",
    );
    let mut event = EventResource::parse(excluded.as_bytes()).unwrap();
    let intent = tca_core::intent::Intent::Split {
        at: "20270126T090000".into(),
        uid: "tail@tca".into(),
        href: "/dav/calendars/me/work/tail.ics".into(),
        phase: tca_core::intent::SplitPhase::None,
        changes: None,
    };
    assert!(intent.replay_over(&mut event).is_err());
    assert_eq!(event.to_bytes(), excluded.as_bytes());
}

#[test]
fn a_truncated_split_cannot_be_discarded_away() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();
    // The truncate landed on the server; only the tail create still owes.
    store
        .set_intent(
            change,
            &json!({
                "v": 1, "at": "20270126T090000", "uid": "tail@tca",
                "href": "/dav/calendars/me/work/tail.ics", "phase": "confirmed"
            }),
        )
        .unwrap();
    assert!(matches!(
        pending::discard_change(&mut store, change),
        Err(pending::PendingError::WrongState(_))
    ));
    assert_eq!(
        store.pending_changes().unwrap().len(),
        1,
        "still there to finish"
    );
}

#[test]
fn a_confirmed_split_in_a_gone_calendar_can_be_retired() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();
    store
        .set_intent(
            change,
            &json!({
                "v": 1, "at": "20270126T090000", "uid": "tail@tca",
                "href": "/dav/calendars/me/work/tail.ics", "phase": "confirmed"
            }),
        )
        .unwrap();
    store.mark_calendar_gone(cal).unwrap();

    pending::discard_change(&mut store, change).unwrap();
    assert!(
        store
            .server_copy(cal, "/dav/calendars/me/work/tail.ics")
            .unwrap()
            .is_none()
    );
    assert!(store.pending_changes().unwrap().is_empty());
}

/// The Move's create may have landed, so only finishing it settles where the
/// Event is. Once the source Calendar is Gone it can't be finished.
#[test]
fn a_move_being_sent_can_be_retired_only_when_its_calendar_is_gone() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let other = add_other_calendar(&store);
    let href = "/dav/calendars/me/other/standup.ics";
    let change = pending::queue_move(
        &mut store,
        &target(cal, STANDUP_HREF),
        other,
        href,
        STANDUP.as_bytes(),
        STANDUP.as_bytes(),
        None,
    )
    .unwrap();
    let mut sent = store.pending_changes().unwrap()[0].intent.clone();
    sent["phase"] = json!("attempted");
    store.set_intent(change, &sent).unwrap();

    pending::discard_change(&mut store, change).unwrap_err();
    assert!(store.server_copy(other, href).unwrap().is_some());

    store.mark_calendar_gone(cal).unwrap();
    pending::discard_change(&mut store, change).unwrap();
    assert!(store.server_copy(other, href).unwrap().is_none());
    assert!(store.pending_changes().unwrap().is_empty());
}

/// The Create of the moved Event is still under way: discarding the Move
/// must not queue another one.
#[test]
fn discarding_the_move_of_an_event_being_created_keeps_its_one_create() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let other = add_other_calendar(&store);
    let href = "/dav/calendars/me/work/fresh.ics";
    let fresh = STANDUP.replace("standup@tca", "fresh@tca");
    let create = pending::queue_create(&mut store, cal, href, fresh.as_bytes()).unwrap();
    store
        .set_intent(
            create,
            &json!({"v": 1, "uid": "fresh@tca", "claimed": true}),
        )
        .unwrap();
    let change = pending::queue_move(
        &mut store,
        &target(cal, href),
        other,
        "/dav/calendars/me/other/fresh.ics",
        fresh.as_bytes(),
        fresh.as_bytes(),
        None,
    )
    .unwrap();
    assert_eq!(store.pending_changes().unwrap().len(), 2);

    pending::discard_change(&mut store, change).unwrap();

    let left = store.pending_changes().unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0].id, create);
    assert!(store.local_event(cal, "fresh@tca").unwrap().is_some());
    assert!(store.local_event(other, "fresh@tca").unwrap().is_none());
}

#[test]
fn a_split_cannot_be_restored_as_only_its_head() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();
    store.mark_conflict(change, pending::EVENT_GONE).unwrap();
    assert!(pending::resolve_restore(&mut store, change, "/dav/calendars/me/work/x.ics").is_err());
}

#[test]
fn an_amended_intent_is_not_settled_by_the_revision_that_was_sent() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let target = target(cal, STANDUP_HREF);
    let change = pending::queue_reply(
        &store,
        &target,
        "standup@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();
    let sent = store.pending_changes().unwrap()[0].revision;

    // The user amends ACCEPTED to TENTATIVE while the ACCEPTED push is in
    // flight: the landed PUT settles only the revision it sent.
    pending::queue_reply(
        &store,
        &target,
        "standup@tca",
        "mailto:me@example.com",
        "TENTATIVE",
    )
    .unwrap();
    assert!(!store.remove_change_at_revision(change, sent).unwrap());
    assert_eq!(
        store.pending_changes().unwrap().len(),
        1,
        "the amendment remains"
    );
    let current = store.pending_changes().unwrap()[0].revision;
    assert!(store.remove_change_at_revision(change, current).unwrap());
    assert!(store.pending_changes().unwrap().is_empty());
}

#[test]
fn a_server_copy_without_an_etag_is_not_a_local_row() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    // STANDUP was recorded with ETag "1" by the helper; re-record without
    // one, as Nextcloud's dropped ETag arrives: still server-origin.
    store
        .record_server_copy(cal, STANDUP_HREF, None, STANDUP.as_bytes())
        .unwrap();
    assert!(matches!(
        pending::queue_create(&mut store, cal, STANDUP_HREF, STANDUP.as_bytes()),
        Err(pending::PendingError::Store(
            tca_core::store::StoreError::NotALocalRow(_)
        ))
    ));
}

#[test]
fn deleting_an_unsent_create_cancels_it_and_its_dependents() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let href = "/dav/calendars/me/work/fresh.ics";
    let fresh = STANDUP.replace("standup@tca", "fresh@tca");
    pending::queue_create(&mut store, cal, href, fresh.as_bytes()).unwrap();
    pending::queue_retitle(&store, &target(cal, href), "Renamed").unwrap();

    // Never claimed for push: the delete cancels the create and its
    // dependent retitle atomically instead of queueing a delete for a
    // resource the server has never seen.
    assert_eq!(
        pending::queue_delete(&mut store, &target(cal, href), false).unwrap(),
        None
    );
    assert!(store.server_copy(cal, href).unwrap().is_none());
    assert!(store.pending_changes().unwrap().is_empty());
    assert_eq!(
        store.occurrences(window(), &TimeZone::UTC).unwrap().len(),
        1
    );
}

#[test]
fn a_delete_of_a_claimed_create_still_queues_normally() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let href = "/dav/calendars/me/work/fresh.ics";
    let fresh = STANDUP.replace("standup@tca", "fresh@tca");
    pending::queue_create(&mut store, cal, href, fresh.as_bytes()).unwrap();
    // A push already claimed it (its PUT may be on the wire or landed):
    // deleting goes through the queued path, never cancellation.
    let create = store.pending_changes().unwrap()[0].id;
    store
        .set_intent(
            create,
            &json!({"v": 1, "uid": "fresh@tca", "claimed": true}),
        )
        .unwrap();

    let delete = pending::queue_delete(&mut store, &target(cal, href), false).unwrap();
    assert!(delete.is_some());
    assert_eq!(store.pending_changes().unwrap().len(), 2);
}

#[test]
fn marking_a_discarded_change_reports_no_row() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let change = pending::queue_retitle(&store, &target(cal, STANDUP_HREF), "Daily").unwrap();
    assert!(
        store
            .set_intent_checked(change, &json!({"v": 1, "summary": "Daily"}))
            .unwrap()
    );
    store.remove_change(change).unwrap();
    assert!(
        !store
            .set_intent_checked(change, &json!({"v": 1, "summary": "Daily"}))
            .unwrap()
    );
}

#[test]
fn a_split_after_a_retitle_births_its_tail_with_the_new_summary() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let head = target(cal, SERIES_HREF);
    pending::queue_retitle(&store, &head, "Renamed").unwrap();
    pending::queue_split(
        &mut store,
        &head,
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();

    // The tail is composed from the local view, so it already carries
    // the retitle instead of the stored copy's stale summary.
    let tail = store
        .server_copy(cal, "/dav/calendars/me/work/tail.ics")
        .unwrap()
        .unwrap();
    let tail = EventResource::parse(&tail.raw).unwrap();
    let window = "2027-01-20T00:00:00Z".parse::<Timestamp>().unwrap()
        .."2027-02-15T00:00:00Z".parse::<Timestamp>().unwrap();
    let summaries: Vec<_> = tail
        .occurrences(window, &TimeZone::UTC)
        .into_iter()
        .map(|occurrence| occurrence.summary)
        .collect();
    assert_eq!(summaries, ["Renamed", "Renamed", "Renamed"]);
}

#[test]
fn cancelling_a_create_preserves_its_split_tail_as_a_create() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let head_href = "/dav/calendars/me/work/fresh-series.ics";
    let tail_href = "/dav/calendars/me/work/fresh-tail.ics";
    pending::queue_create(&mut store, cal, head_href, SERIES.as_bytes()).unwrap();
    pending::queue_split(
        &mut store,
        &target(cal, head_href),
        "20270126T090000",
        "tail@tca",
        tail_href,
        None,
    )
    .unwrap();

    // Deleting the unclaimed head cancels it — and preserves the tail
    // it already split off as a Create of its own, so no visible row
    // is ever left without an intent to push it.
    let gone = pending::queue_delete(&mut store, &target(cal, head_href), false).unwrap();
    assert_eq!(gone, None);
    assert!(store.server_copy(cal, head_href).unwrap().is_none());
    let tail = store.server_copy(cal, tail_href).unwrap().unwrap();
    assert!(tail.local);
    let changes = store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "create");
    assert_eq!(changes[0].target.href, tail_href);
}

#[test]
fn a_phase_transition_only_applies_from_the_expected_phase() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();
    let attempted = json!({
        "v": 1, "at": "20270126T090000", "uid": "tail@tca",
        "href": "/dav/calendars/me/work/tail.ics", "phase": "attempted"
    });
    // Wrong expectation (none -> confirmed skipping attempted): refused.
    let confirmed = json!({
        "v": 1, "at": "20270126T090000", "uid": "tail@tca",
        "href": "/dav/calendars/me/work/tail.ics", "phase": "confirmed"
    });
    // Wrong revision (a stale snapshot): refused, intent untouched.
    assert_eq!(
        store
            .set_intent_at_revision(change, 999, &attempted)
            .unwrap(),
        None
    );
    assert_eq!(store.pending_changes().unwrap()[0].intent["phase"], "none");
    // Right revision applies and bumps it; the replayed old revision
    // then refuses, so a stale pusher cannot clear a confirmed phase.
    assert_eq!(
        store.set_intent_at_revision(change, 0, &attempted).unwrap(),
        Some(1)
    );
    assert_eq!(
        store.set_intent_at_revision(change, 0, &confirmed).unwrap(),
        None
    );
    assert_eq!(
        store.set_intent_at_revision(change, 1, &confirmed).unwrap(),
        Some(2)
    );
    let cleared = json!({
        "v": 1, "at": "20270126T090000", "uid": "tail@tca",
        "href": "/dav/calendars/me/work/tail.ics", "phase": "none"
    });
    assert_eq!(
        store.set_intent_at_revision(change, 1, &cleared).unwrap(),
        None
    );
    assert_eq!(
        store.pending_changes().unwrap()[0].intent["phase"],
        "confirmed"
    );
}

#[test]
fn confirming_a_truncate_is_the_users_recovery_for_an_attempted_split() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();
    store
        .set_intent(
            change,
            &json!({
                "v": 1, "at": "20270126T090000", "uid": "tail@tca",
                "href": "/dav/calendars/me/work/tail.ics", "phase": "attempted"
            }),
        )
        .unwrap();
    store
        .mark_conflict(change, pending::OCCURRENCE_GONE)
        .unwrap();

    pending::resolve_confirm_truncate(&store, change).unwrap();
    let changes = store.pending_changes().unwrap();
    assert_eq!(changes[0].state, ChangeState::Pending);
    assert_eq!(changes[0].intent["phase"], "confirmed");
}

#[test]
fn a_server_deletion_never_tombstones_a_local_row() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let href = "/dav/calendars/me/work/fresh.ics";
    let fresh = STANDUP.replace("standup@tca", "fresh@tca");
    pending::queue_create(&mut store, cal, href, fresh.as_bytes()).unwrap();

    // A pull that observed 404 (queued during its GET) must not hide
    // the unsent local Event.
    assert!(!store.record_server_deletion_if_server(cal, href).unwrap());
    let row = store.server_copy(cal, href).unwrap().unwrap();
    assert!(row.local && !row.deleted);

    // The server-origin row beside it records the deletion normally
    // (and, with nothing referencing it, is purged outright).
    assert!(
        store
            .record_server_deletion_if_server(cal, STANDUP_HREF)
            .unwrap()
    );
    assert!(store.server_copy(cal, STANDUP_HREF).unwrap().is_none());
}

#[test]
fn cancelling_a_create_rolls_back_when_a_tail_insert_fails() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let head = "/dav/calendars/me/work/head.ics";
    pending::queue_create(&mut store, cal, head, SERIES.as_bytes()).unwrap();
    // A tail href with no stored row violates the pending_changes FK:
    // the whole cancel transaction must roll back.
    let result = store.apply_cancellation(
        cal,
        &[head.to_string()],
        &[(
            "/dav/calendars/me/work/missing.ics".into(),
            9999,
            json!({"v": 1, "uid": "x@tca", "claimed": false}),
        )],
        None,
    );
    assert!(result.is_err());
    assert!(
        store.server_copy(cal, head).unwrap().is_some(),
        "head intact"
    );
    assert_eq!(
        store.pending_changes().unwrap().len(),
        1,
        "create intent intact"
    );
}

#[test]
fn saving_a_split_tail_attempt_only_applies_from_the_expected_revision() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();
    let tail_raw = store
        .server_copy(cal, "/dav/calendars/me/work/tail.ics")
        .unwrap()
        .unwrap()
        .raw
        .clone();
    let attempted = json!({
        "v": 1, "at": "20270126T090000", "uid": "tail@tca",
        "href": "/dav/calendars/me/work/tail.ics", "phase": "attempted"
    });
    // Stale revision: refused, and no tail row is written.
    let missing = "/dav/calendars/me/work/other-tail.ics";
    assert_eq!(
        store
            .save_split_tail_attempt(change, "none", 999, &attempted, cal, missing, &tail_raw)
            .unwrap(),
        None
    );
    assert!(store.server_copy(cal, missing).unwrap().is_none());
    // Right revision at the right phase: applies atomically.
    assert_eq!(
        store
            .save_split_tail_attempt(change, "none", 0, &attempted, cal, missing, &tail_raw)
            .unwrap(),
        Some(1)
    );
    assert!(store.server_copy(cal, missing).unwrap().is_some());
}

#[test]
fn deleting_both_sides_of_an_unsent_split_cancels_both() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let head_href = "/dav/calendars/me/work/head.ics";
    let tail_href = "/dav/calendars/me/work/tail.ics";
    pending::queue_create(&mut store, cal, head_href, SERIES.as_bytes()).unwrap();
    pending::queue_split(
        &mut store,
        &target(cal, head_href),
        "20270126T090000",
        "tail@tca",
        tail_href,
        None,
    )
    .unwrap();
    // The user deletes the tail, then the head: cancelling the head
    // must not promote the (also deleted) tail back to a Create.
    pending::queue_delete(&mut store, &target(cal, tail_href), false).unwrap();
    assert_eq!(
        pending::queue_delete(&mut store, &target(cal, head_href), false).unwrap(),
        None
    );
    assert!(store.server_copy(cal, head_href).unwrap().is_none());
    assert!(store.server_copy(cal, tail_href).unwrap().is_none());
    assert!(store.pending_changes().unwrap().is_empty());
}

#[test]
fn a_claimed_create_cannot_be_discarded_mid_flight() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let href = "/dav/calendars/me/work/fresh.ics";
    let fresh = STANDUP.replace("standup@tca", "fresh@tca");
    let create = pending::queue_create(&mut store, cal, href, fresh.as_bytes()).unwrap();
    store
        .set_intent(
            create,
            &json!({"v": 1, "uid": "fresh@tca", "claimed": true}),
        )
        .unwrap();
    assert!(matches!(
        pending::discard_change(&mut store, create),
        Err(pending::PendingError::WrongState(_))
    ));
    assert!(store.server_copy(cal, href).unwrap().is_some());
    assert_eq!(store.pending_changes().unwrap().len(), 1);
}

#[test]
fn a_claimed_create_in_a_gone_calendar_can_be_retired() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let href = "/dav/calendars/me/work/fresh.ics";
    let fresh = STANDUP.replace("standup@tca", "fresh@tca");
    let create = pending::queue_create(&mut store, cal, href, fresh.as_bytes()).unwrap();
    store
        .set_intent(
            create,
            &json!({"v": 1, "uid": "fresh@tca", "claimed": true}),
        )
        .unwrap();
    store.mark_calendar_gone(cal).unwrap();

    pending::discard_change(&mut store, create).unwrap();
    assert!(store.server_copy(cal, href).unwrap().is_none());
    assert!(store.pending_changes().unwrap().is_empty());
}

#[test]
fn retiring_a_claimed_create_in_a_gone_calendar_keeps_its_tail_as_a_gone_conflict() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let head_href = "/dav/calendars/me/work/fresh-series.ics";
    let tail_href = "/dav/calendars/me/work/fresh-tail.ics";
    let create = pending::queue_create(&mut store, cal, head_href, SERIES.as_bytes()).unwrap();
    pending::queue_split(
        &mut store,
        &target(cal, head_href),
        "20270126T090000",
        "tail@tca",
        tail_href,
        None,
    )
    .unwrap();
    store
        .set_intent(
            create,
            &json!({"v": 1, "uid": "weekly@tca", "claimed": true}),
        )
        .unwrap();
    store.mark_calendar_gone(cal).unwrap();

    pending::discard_change(&mut store, create).unwrap();

    let changes = store.pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "create");
    assert_eq!(changes[0].target.href, tail_href);
    assert!(matches!(
        changes[0].state,
        ChangeState::Conflict(ref reason) if reason == "calendar-gone"
    ));
}

#[test]
fn saving_a_recomposed_tail_keeps_its_pending_delete_hidden() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();
    pending::queue_delete(
        &mut store,
        &target(cal, "/dav/calendars/me/work/tail.ics"),
        false,
    )
    .unwrap();
    let tail_raw = store
        .server_copy(cal, "/dav/calendars/me/work/tail.ics")
        .unwrap()
        .unwrap()
        .raw
        .clone();

    let attempted = json!({
        "v": 1, "at": "20270126T090000", "uid": "tail@tca",
        "href": "/dav/calendars/me/work/tail.ics", "phase": "attempted"
    });
    assert_eq!(
        store
            .save_split_tail_attempt(
                change,
                "none",
                0,
                &attempted,
                cal,
                "/dav/calendars/me/work/tail.ics",
                &tail_raw,
            )
            .unwrap(),
        Some(1)
    );
    let tail = store
        .server_copy(cal, "/dav/calendars/me/work/tail.ics")
        .unwrap()
        .unwrap();
    assert!(tail.deleted, "the queued Delete still hides the tail");
}

#[test]
fn settle_gone_only_applies_at_the_expected_etag_and_revision() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = pending::queue_split(
        &mut store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap();
    // Seed the phase the settlement exists to clear: starting from
    // `none` would let a settlement that never rewrites the intent
    // (or never bumps its revision) pass unnoticed.
    let attempted = json!({
        "v": 1, "at": "20270126T090000", "uid": "tail@tca",
        "href": "/dav/calendars/me/work/tail.ics", "phase": "attempted"
    });
    assert!(store.set_intent_checked(change, &attempted).unwrap());
    let seeded_version = store
        .server_copy(cal, SERIES_HREF)
        .unwrap()
        .unwrap()
        .version;
    let cleared = json!({
        "v": 1, "at": "20270126T090000", "uid": "tail@tca",
        "href": "/dav/calendars/me/work/tail.ics", "phase": "none"
    });
    let preserved = |store: &Store, what: &str| {
        let current = store.pending_changes().unwrap();
        assert_eq!(
            current[0].intent["phase"], "attempted",
            "{what}: phase preserved"
        );
        assert_eq!(current[0].revision, 0, "{what}: revision preserved");
        let row = store.server_copy(cal, SERIES_HREF).unwrap().unwrap();
        assert!(!row.deleted, "{what}: nothing was tombstoned");
    };
    // Stale ETag (a concurrent push stored a newer copy): refuses.
    assert!(
        !store
            .settle_gone(
                change,
                0,
                cal,
                SERIES_HREF,
                Some("\"other\""),
                Some(SERIES.as_bytes()),
                Some(seeded_version),
                Some(&cleared),
                false
            )
            .unwrap()
    );
    preserved(&store, "stale etag");
    // Right ETag, wrong bytes (a no-ETag server replaced the copy):
    // refuses too, rather than treating equal validators as proof.
    assert!(
        !store
            .settle_gone(
                change,
                0,
                cal,
                SERIES_HREF,
                Some("\"1\""),
                Some(b"different bytes"),
                Some(seeded_version),
                Some(&cleared),
                false
            )
            .unwrap()
    );
    preserved(&store, "drifted bytes");
    // Right ETag and bytes, stale version (the row was stored again
    // meanwhile — e.g. a pull of an identically recreated copy):
    // refuses too, which neither ETag nor bytes alone could tell.
    assert!(
        !store
            .settle_gone(
                change,
                0,
                cal,
                SERIES_HREF,
                Some("\"1\""),
                Some(SERIES.as_bytes()),
                Some(seeded_version + 1),
                Some(&cleared),
                false
            )
            .unwrap()
    );
    preserved(&store, "stale version");
    // Right ETag and bytes, wrong revision: refuses as well.
    assert!(
        !store
            .settle_gone(
                change,
                99,
                cal,
                SERIES_HREF,
                Some("\"1\""),
                Some(SERIES.as_bytes()),
                Some(seeded_version),
                Some(&cleared),
                false
            )
            .unwrap()
    );
    preserved(&store, "stale revision");
    // Both right: phase cleared and row tombstoned in one transaction,
    // the revision advancing with the rewrite.
    assert!(
        store
            .settle_gone(
                change,
                0,
                cal,
                SERIES_HREF,
                Some("\"1\""),
                Some(SERIES.as_bytes()),
                Some(seeded_version),
                Some(&cleared),
                false
            )
            .unwrap()
    );
    let row = store.server_copy(cal, SERIES_HREF).unwrap().unwrap();
    assert!(row.deleted);
    let current = store.pending_changes().unwrap();
    assert_eq!(
        current[0].intent["phase"], "none",
        "phase cleared by settlement"
    );
    assert_eq!(current[0].revision, 1, "revision advanced by settlement");
}

#[test]
fn a_reverted_split_is_not_promoted_when_its_head_create_is_cancelled() {
    // A read-only reversion stood the Split (and a retitle of its
    // tail) down and tombstoned the tail row. Cancelling the
    // unclaimed head Create runs the shared descendant traversal:
    // the reverted Split is settled history, so its tail must not be
    // promoted to a pending Create that a later writable push would
    // send. An active Split's tail still promotes (see
    // `cancelling_a_create_preserves_its_split_tail_as_a_create`).
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let head_href = "/dav/calendars/me/work/fresh-series.ics";
    let tail_href = "/dav/calendars/me/work/fresh-tail.ics";
    pending::queue_create(&mut store, cal, head_href, SERIES.as_bytes()).unwrap();
    let split = pending::queue_split(
        &mut store,
        &target(cal, head_href),
        "20270126T090000",
        "tail@tca",
        tail_href,
        None,
    )
    .unwrap();
    let retitle = pending::queue_retitle(&store, &target(cal, tail_href), "Mine").unwrap();
    store
        .mark_reverted_with_reason(split, pending::READ_ONLY_CALENDAR)
        .unwrap();
    store
        .mark_reverted_with_reason(retitle, pending::READ_ONLY_CALENDAR)
        .unwrap();
    store.tombstone(cal, tail_href).unwrap();

    let gone = pending::queue_delete(&mut store, &target(cal, head_href), false).unwrap();
    assert_eq!(gone, None);
    let changes = store.pending_changes().unwrap();
    assert!(
        changes.iter().all(|change| change.kind != "create"),
        "no pending Create was promoted for the reverted tail: {changes:?}"
    );
    let tail = store.server_copy(cal, tail_href).unwrap().unwrap();
    assert!(tail.deleted, "the reverted tail stays stood down");
}

#[test]
fn a_description_is_stored_as_v3_and_read_back() {
    use tca_core::ical::{Changes, Edit, Kind};
    use tca_core::intent::Intent;
    let intent = Intent::Edit(Edit::Update(Changes {
        description: Some("Agenda".into()),
        ..Changes::default()
    }));
    let (name, payload) = intent.to_stored();
    // v2 would be accepted by the older reader, which drops the description.
    assert_eq!(payload["v"], 3, "{payload}");
    assert_eq!(Intent::from_stored(name, &payload), Some(intent));

    // A combined edit stays v3 even beside v2's own markers.
    let combined = Intent::Edit(Edit::Update(Changes {
        description: Some("Agenda".into()),
        times: Some((1_797_465_600, 1_797_552_000)),
        kind: Some(Kind::AllDay),
        all_day: true,
        ..Changes::default()
    }));
    let (name, payload) = combined.to_stored();
    assert_eq!(payload["v"], 3, "{payload}");
    assert!(Intent::from_stored(name, &payload).is_some());

    // v3 marks Changes only, like v2.
    assert_eq!(
        Intent::from_stored("delete", &serde_json::json!({"v": 3})),
        None
    );
}

/// Every kind of change survives the Store. One whose payload misses
/// something it can't do without is unreadable, never half-read.
#[test]
fn every_intent_is_read_back_whole_or_not_at_all() {
    use tca_core::ical::{Changes, Edit, Patch};
    use tca_core::intent::{Back, Intent, SplitPhase};
    let parse = |raw: &str| EventResource::parse(raw.as_bytes()).unwrap();
    let patch = Patch::between(
        &parse(STANDUP),
        &parse(&STANDUP.replace("SUMMARY:Standup", "SUMMARY:Daily")),
    );
    assert_ne!(patch, Patch::default());
    let retitled = || Changes {
        summary: Some("Daily".into()),
        ..Changes::default()
    };
    let split = |phase, changes| Intent::Split {
        at: "20270126T090000".into(),
        uid: "tail@tca".into(),
        href: "/cal/tail.ics".into(),
        phase,
        changes,
    };
    let moved = |phase, changes, back| Intent::Move {
        calendar_id: 7,
        href: "/other/standup.ics".into(),
        uid: "standup@tca".into(),
        phase,
        base_etag: Some("\"1\"".into()),
        await_create: true,
        changes,
        back,
    };
    let back = Back {
        expected: "BEGIN:VCALENDAR".into(),
        patch: patch.clone(),
    };
    let rejoin = |split| Intent::Rejoin {
        uid: "standup@tca".into(),
        expected: "BEGIN:VCALENDAR".into(),
        patch: patch.clone(),
        href: "/cal/tail.ics".into(),
        tail: "BEGIN:VCALENDAR".into(),
        split,
    };
    let delete = |flag: usize| Intent::Delete {
        force: flag == 0,
        await_create: flag == 1,
        theirs: flag == 2,
        base_etag: Some("\"1\"".into()),
        expected: Some("BEGIN:VCALENDAR".into()),
    };
    // Each with fields to leave out, one at a time: without any of them it
    // is unreadable.
    let intents: Vec<(Intent, &[&str])> = vec![
        (
            Intent::Create {
                uid: "standup@tca".into(),
                claimed: true,
            },
            &[],
        ),
        (Intent::Edit(Edit::SetSummary("Daily".into())), &["summary"]),
        (Intent::Edit(Edit::Update(retitled())), &[]),
        (
            Intent::Edit(Edit::Occurrence {
                recurrence_id: "20270126T090000".into(),
                changes: retitled(),
            }),
            &["recurrence_id"],
        ),
        (
            Intent::Edit(Edit::SetPartstat {
                attendee: "mailto:me@example.com".into(),
                partstat: "ACCEPTED".into(),
                recurrence_id: "20270126T090000".into(),
                resend: true,
                uid: "invite@tca".into(),
            }),
            &["attendee", "partstat"],
        ),
        (delete(0), &[]),
        (delete(1), &[]),
        (delete(2), &[]),
        (
            Intent::Restore {
                uid: "standup@tca".into(),
                patch: patch.clone(),
            },
            &["uid", "patch"],
        ),
        (rejoin(false), &["uid", "expected", "patch", "href", "tail"]),
        (rejoin(true), &["uid", "expected", "patch", "href", "tail"]),
        (
            Intent::Exclude {
                recurrence_id: "20270126T090000".into(),
            },
            &["recurrence_id"],
        ),
        (
            Intent::Truncate {
                at: "20270126T090000".into(),
            },
            &["at"],
        ),
        (split(SplitPhase::None, None), &["at", "uid", "href"]),
        (split(SplitPhase::Attempted, Some(retitled())), &["at"]),
        (split(SplitPhase::Confirmed, None), &["at"]),
        (
            moved(SplitPhase::None, None, None),
            &["calendar_id", "href", "uid"],
        ),
        (moved(SplitPhase::Attempted, Some(retitled()), None), &[]),
        (moved(SplitPhase::Confirmed, None, Some(back)), &[]),
    ];
    for (intent, required) in intents {
        let (kind, payload) = intent.to_stored();
        assert_eq!(
            Intent::from_stored(kind, &payload),
            Some(intent),
            "{payload}"
        );
        for field in required {
            let mut without = payload.clone();
            without.as_object_mut().unwrap().remove(*field).unwrap();
            assert_eq!(
                Intent::from_stored(kind, &without),
                None,
                "{kind} without {field}"
            );
        }
        let mut newer = payload.clone();
        newer["v"] = json!(9);
        assert_eq!(Intent::from_stored(kind, &newer), None, "{kind} v9");
    }
    assert_eq!(Intent::from_stored("unheard-of", &json!({"v": 1})), None);
    let (kind, mut payload) = moved(SplitPhase::None, None, None).to_stored();
    payload["back"] = json!("no Undo at all");
    assert_eq!(Intent::from_stored(kind, &payload), None);
}

#[test]
fn a_class_is_stored_as_v5_and_read_back() {
    use tca_core::ical::{Changes, Edit, EventClass};
    use tca_core::intent::Intent;
    for class in [
        EventClass::Private,
        EventClass::Confidential,
        EventClass::Public,
    ] {
        let intent = Intent::Edit(Edit::Update(Changes {
            class: Some(class),
            ..Changes::default()
        }));
        let (name, payload) = intent.to_stored();
        // A v4 reader would drop the class silently.
        assert_eq!(payload["v"], 5, "{payload}");
        assert_eq!(Intent::from_stored(name, &payload), Some(intent));
    }
    // v5 marks Changes only, like the versions before it.
    assert_eq!(
        Intent::from_stored("delete", &serde_json::json!({"v": 5})),
        None
    );
}
#[test]
fn a_resend_reply_is_stored_and_read_back() {
    use tca_core::ical::Edit;
    use tca_core::intent::Intent;
    let reply = |resend, uid: &str| {
        Intent::Edit(Edit::SetPartstat {
            attendee: "mailto:me@example.com".into(),
            partstat: "ACCEPTED".into(),
            recurrence_id: "20270112T090000Z".into(),
            resend,
            uid: uid.into(),
        })
    };
    let (name, payload) = reply(true, "invite@tca").to_stored();
    assert_eq!(name, "reply");
    assert_eq!(payload["resend"], true, "{payload}");
    assert_eq!(payload["uid"], "invite@tca", "{payload}");
    assert_eq!(
        Intent::from_stored(name, &payload),
        Some(reply(true, "invite@tca"))
    );
    // An ordinary answer, and a payload written before resends existed,
    // both read as a plain Reply.
    let (_, plain) = reply(false, "invite@tca").to_stored();
    assert_eq!(
        Intent::from_stored("reply", &plain),
        Some(reply(false, "invite@tca"))
    );
    // An unknown UID keeps the payload older readers know.
    let (_, anonymous) = reply(false, "").to_stored();
    assert!(anonymous.get("uid").is_none(), "{anonymous}");
    let legacy = serde_json::json!({
        "v": 1, "attendee": "mailto:me@example.com",
        "partstat": "ACCEPTED", "recurrence_id": "20270112T090000Z",
    });
    assert_eq!(
        Intent::from_stored("reply", &legacy),
        Some(reply(false, ""))
    );
}

#[test]
fn a_switch_of_kind_is_stored_as_v2_and_read_back() {
    use tca_core::ical::{Changes, Edit, Kind};
    use tca_core::intent::Intent;
    for kind in [Kind::AllDay, Kind::Timed("Europe/Berlin".into())] {
        let intent = Intent::Edit(Edit::Update(Changes {
            times: Some((1_797_465_600, 1_797_552_000)),
            all_day: kind == Kind::AllDay,
            kind: Some(kind),
            ..Changes::default()
        }));
        let (name, payload) = intent.to_stored();
        assert_eq!(payload["v"], 2, "{payload}");
        assert_eq!(Intent::from_stored(name, &payload), Some(intent));
    }
}

#[test]
fn attendee_edits_survive_storage() {
    use tca_core::ical::{AttendeeChange, AttendeeRole, Changes, Edit};
    use tca_core::intent::Intent;

    let intent = Intent::Edit(Edit::Update(Changes {
        organizer: Some("mailto:me@example.com".into()),
        attendees: vec![
            AttendeeChange::Add {
                address: "one@example.org".into(),
                name: Some("One".into()),
                role: AttendeeRole::Optional,
            },
            AttendeeChange::Remove {
                address: "two@example.org".into(),
            },
            AttendeeChange::Update {
                address: "three@example.org".into(),
                name: None,
                role: Some(AttendeeRole::Chair),
            },
        ],
        ..Changes::default()
    }));
    let (kind, stored) = intent.to_stored();
    assert_eq!(Intent::from_stored(kind, &stored), Some(intent));
    // What doesn't read is not the same as nothing.
    for (field, value) in [
        ("attendees", serde_json::json!([{"add": 1}])),
        ("organizer", serde_json::json!(1)),
    ] {
        let mut broken = stored.clone();
        broken[field] = value;
        assert_eq!(Intent::from_stored(kind, &broken), None, "{field}");
    }
}

#[test]
fn queueing_and_discarding_emit_pending_lifecycle_records() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let target = target(cal, STANDUP_HREF);
    let (queued, records) =
        tca_core::logging::capture(|| pending::queue_retitle(&store, &target, "Canary title"));
    let id = queued.unwrap();
    let lines = records
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(lines.contains("pending"), "{lines}");
    assert!(lines.contains("kind=queued"), "{lines}");
    assert!(lines.contains(&format!("change={}", id.raw())), "{lines}");
    assert!(!lines.contains("Canary title"), "{lines}");

    let (discarded, records) =
        tca_core::logging::capture(|| pending::discard_change(&mut store, id));
    discarded.unwrap();
    let lines = records
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(lines.contains("kind=discarded"), "{lines}");
    assert!(lines.contains(&format!("change={}", id.raw())), "{lines}");
}

fn why(err: pending::PendingError) -> String {
    err.to_string()
}

fn queued_split(store: &mut Store, cal: CalendarId) -> ChangeId {
    pending::queue_split(
        store,
        &target(cal, SERIES_HREF),
        "20270126T090000",
        "tail@tca",
        "/dav/calendars/me/work/tail.ics",
        None,
    )
    .unwrap()
}

#[test]
fn a_resolution_meant_for_another_change_is_refused_and_leaves_it_alone() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let change = pending::queue_retitle(&store, &target(cal, STANDUP_HREF), "Daily").unwrap();
    store.mark_conflict(change, pending::EVENT_GONE).unwrap();

    assert_eq!(
        why(pending::resolve_delete_anyway(&store, change).unwrap_err()),
        "only a delete can delete anyway"
    );
    assert_eq!(
        why(pending::resolve_confirm_truncate(&store, change).unwrap_err()),
        "only a Split has a truncate to confirm"
    );
    assert_eq!(
        store.pending_changes().unwrap()[0].state,
        ChangeState::Conflict(pending::EVENT_GONE.into())
    );

    store.remove_change(change).unwrap();
    let reply = pending::queue_reply(
        &store,
        &target(cal, STANDUP_HREF),
        "standup@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();
    assert_eq!(
        why(pending::resolve_restore(&mut store, reply, "/new.ics").unwrap_err()),
        "a Reply to a deleted Invitation needs no restoring"
    );
}

#[test]
fn a_split_never_sent_has_no_truncate_to_confirm() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let change = queued_split(&mut store, cal);
    assert_eq!(
        why(pending::resolve_confirm_truncate(&store, change).unwrap_err()),
        "this Split never attempted its truncate"
    );
    assert_eq!(store.pending_changes().unwrap()[0].intent["phase"], "none");
}

#[test]
fn a_change_tca_cannot_read_is_refused_by_every_resolution() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let change = pending::queue_retitle(&store, &target(cal, STANDUP_HREF), "Daily").unwrap();
    store.set_intent(change, &json!({"v": 999})).unwrap();

    assert_eq!(
        why(pending::resolve_delete_anyway(&store, change).unwrap_err()),
        "only a delete can delete anyway"
    );
    assert_eq!(
        why(pending::resolve_restore(&mut store, change, "/new.ics").unwrap_err()),
        "an unreadable intent cannot be restored"
    );
    assert_eq!(
        why(pending::resolve_confirm_truncate(&store, change).unwrap_err()),
        "an unreadable intent cannot be confirmed"
    );
    // What the server has is all there is to copy.
    assert_eq!(
        pending::change_bytes(&store, change).unwrap(),
        STANDUP.as_bytes()
    );
}

#[test]
fn a_change_already_gone_cannot_be_resolved() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let change = pending::queue_retitle(&store, &target(cal, STANDUP_HREF), "Daily").unwrap();
    store.remove_change(change).unwrap();

    let gone = "no such Pending change";
    assert_eq!(
        why(pending::resolve_delete_anyway(&store, change).unwrap_err()),
        gone
    );
    assert_eq!(
        why(pending::resolve_restore(&mut store, change, "/new.ics").unwrap_err()),
        gone
    );
    assert_eq!(
        why(pending::resolve_confirm_truncate(&store, change).unwrap_err()),
        gone
    );
    assert_eq!(
        why(pending::change_bytes(&store, change).unwrap_err()),
        gone
    );
}

#[test]
fn a_cut_no_series_has_queues_no_split() {
    let (_dir, mut store, cal) = store_with(SERIES.as_bytes(), SERIES_HREF);
    let tail = "/dav/calendars/me/work/tail.ics";
    let mut split = |href: &str, at: &str| {
        pending::queue_split(&mut store, &target(cal, href), at, "tail@tca", tail, None)
    };

    let gone = split("/dav/calendars/me/work/gone.ics", "20270126T090000").unwrap_err();
    assert_eq!(
        why(gone),
        "no stored copy to split at /dav/calendars/me/work/gone.ics"
    );
    let unreadable = split(SERIES_HREF, "someday").unwrap_err();
    assert!(
        matches!(unreadable, pending::PendingError::Split(SplitError::BadCut)),
        "{unreadable:?}"
    );
    assert_eq!(why(unreadable), SplitError::BadCut.to_string());

    assert!(store.pending_changes().unwrap().is_empty());
    assert!(store.server_copy(cal, tail).unwrap().is_none());
}

#[test]
fn bytes_that_are_no_event_are_not_queued() {
    let (_dir, mut store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let href = "/dav/calendars/me/work/new.ics";
    let err = pending::queue_create(&mut store, cal, href, b"not an Event").unwrap_err();
    assert!(matches!(err, pending::PendingError::Parse(_)), "{err:?}");
    assert!(!why(err).is_empty());
    assert!(store.pending_changes().unwrap().is_empty());
    assert!(store.server_copy(cal, href).unwrap().is_none());
}

#[test]
fn only_a_refusal_by_the_server_carries_a_status() {
    assert_eq!(pending::rejected_status(&pending::rejected(403)), Some(403));
    assert_eq!(pending::rejected_status("rejected-soon"), None);
    assert_eq!(pending::rejected_status(pending::EVENT_GONE), None);
}

/// A retry the store refuses is told to the caller and to the log.
#[test]
fn a_retry_that_cannot_be_saved_keeps_the_conflict() {
    let (dir, store, cal) = store_with(STANDUP.as_bytes(), STANDUP_HREF);
    let change = pending::queue_retitle(&store, &target(cal, STANDUP_HREF), "Daily").unwrap();
    store.mark_conflict(change, "the Event changed").unwrap();
    rusqlite::Connection::open(dir.path().join("tca.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER broken BEFORE UPDATE ON pending_changes
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();

    let (result, records) = tca_core::logging::capture(|| pending::retry_change(&store, change));
    assert!(why(result.unwrap_err()).contains("disk full"));
    assert!(
        records
            .iter()
            .any(|record| record.level == tca_core::logging::Level::Warn)
    );
    assert_eq!(
        store.pending_changes().unwrap()[0].state,
        ChangeState::Conflict("the Event changed".into())
    );
}
