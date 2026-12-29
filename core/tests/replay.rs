// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Pending-change replay + Conflicts (issue #33, ADR 0005), through the
//! public API only: the hermetic Radicale rig for the real
//! fetch-replay-PUT paths, scripted fakes for the answers no rig gives
//! (a read-only 403, a 401 mid-push, a server that only fails).

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use jiff::{Timestamp, tz::TimeZone};
use tca_core::{
    contract::{self, ErrorKind, Moment},
    ical::{Changes, EventResource, When},
    invitation_changes::{InvitationNotice, take_invitation_notices},
    mutex::lock,
    pending,
    store::{AccountId, CalendarId, ChangeState, NewAccount, Store, Target},
    sync::{Credentials, Sync, SyncError},
};

mod support;

use support::http::{Http, Reply, Route};
use support::radicale::{
    account, creds, event, now, rig_delete, rig_edit, rig_get, rig_put, rig_store as rig, rig_url,
    scratch,
};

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

const INVITATION: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:invite@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T090000Z\r\n\
DTEND:20261214T091500Z\r\n\
SUMMARY:Invitation\r\n\
ORGANIZER:mailto:boss@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@example.com\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

/// Puts one Event on the rig and pulls it into the store.
fn seeded(
    store: &Mutex<Store>,
    account: AccountId,
    cal_href: &str,
    name: &str,
    raw: &[u8],
) -> String {
    rig_put(&format!("{}{cal_href}{name}", rig_url()), raw);
    Sync::new()
        .sync_account(store, &creds(account), now(), false)
        .unwrap();
    format!("{cal_href}{name}")
}

fn target(cal: CalendarId, href: &str) -> Target {
    Target {
        calendar: cal,
        href: href.into(),
        recurrence_id: String::new(),
    }
}

fn summaries(store: &Mutex<Store>) -> Vec<String> {
    let window = "2026-12-01T00:00:00Z".parse::<Timestamp>().unwrap()
        .."2027-03-01T00:00:00Z".parse::<Timestamp>().unwrap();
    lock(store)
        .occurrences(window, &TimeZone::UTC)
        .unwrap()
        .into_iter()
        .map(|stored| stored.occurrence.summary)
        .collect()
}

#[test]
fn a_retitle_pushes_and_stores_what_the_server_answers() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "retitle");
    let href = seeded(&store, id, &scratch.href, "a.ics", &event("a@tca"));
    let target = target(scratch.cal, &href);

    pending::queue_retitle(&lock(&store), &target, "Daily").unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!(report.pushed, 1);
    assert_eq!(report.conflicts, 0);

    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    assert!(on_server.contains("SUMMARY:Daily"), "{on_server}");
    let stored = lock(&store)
        .server_copy(scratch.cal, &href)
        .unwrap()
        .unwrap();
    assert!(stored.etag.is_some(), "the server copy carries its ETag");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    assert_eq!(summaries(&store), ["Daily"]);
}

#[test]
fn an_all_day_end_edit_replays_over_a_concurrent_server_edit() {
    let (_dir, store) = rig();
    let account = account(&store);
    let scratch = scratch(&store, account, "replay", "all-day-end");
    let raw = String::from_utf8(event("all-day@tca"))
        .unwrap()
        .replace("DTSTART:20261214T090000Z", "DTSTART;VALUE=DATE:20261214")
        .replace("DTEND:20261214T091500Z", "DTEND;VALUE=DATE:20261215");
    let href = seeded(&store, account, &scratch.href, "a.ics", raw.as_bytes());
    contract::update_event(
        &mut lock(&store),
        &contract::OccurrenceId {
            calendar_id: scratch.cal.raw(),
            uid: "all-day@tca".into(),
            recurrence_id: None,
        },
        &contract::EventFields {
            start: Some("2026-12-14".into()),
            end: Some("2026-12-17".into()),
            ..Default::default()
        },
        contract::Scope::All,
        "America/New_York",
    )
    .unwrap();
    rig_edit(&format!("{}{href}", rig_url()), |body| {
        body.replace("END:VEVENT", "DESCRIPTION:Theirs\r\nEND:VEVENT")
    });

    let report = Sync::new()
        .push_pending(&store, &creds(account), now())
        .unwrap();
    assert_eq!(report.pushed, 1);
    assert_eq!(report.conflicts, 0);
    let raw = rig_get(&format!("{}{href}", rig_url())).unwrap();
    assert!(raw.contains("DTEND;VALUE=DATE:20261217"), "{raw}");
    assert!(raw.contains("DESCRIPTION:Theirs"), "{raw}");
}

#[test]
fn an_edit_replays_its_new_times_onto_a_concurrent_server_edit() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "edit");
    let href = seeded(&store, id, &scratch.href, "a.ics", &event("a@tca"));
    let target = target(scratch.cal, &href);
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    let changes = Changes {
        summary: Some("Moved".into()),
        location: Some("Room 2".into()),
        times: Some((at("2026-12-15T10:00:00Z"), at("2026-12-15T10:45:00Z"))),
        ..Changes::default()
    };
    pending::queue_edit(&lock(&store), &target, changes).unwrap();
    rig_edit(&format!("{}{href}", rig_url()), |body| {
        body.replace("END:VEVENT", "DESCRIPTION:Theirs\r\nEND:VEVENT")
    });

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    for line in [
        "SUMMARY:Moved",
        "LOCATION:Room 2",
        "DTSTART:20261215T100000Z",
        "DTEND:20261215T104500Z",
        "DESCRIPTION:Theirs",
    ] {
        assert!(on_server.contains(line), "{line} in {on_server}");
    }
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

/// Queues a move of `a.ics`, lets the server rewrite it with `server`,
/// and pushes: the move no longer applies, so it must end a Conflict and
/// leave the server's copy as the server wrote it.
fn a_move_that_no_longer_applies(name: &str, server: impl Fn(&str) -> String) {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", name);
    let href = seeded(&store, id, &scratch.href, "a.ics", &event("a@tca"));
    let target = target(scratch.cal, &href);
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    let changes = Changes {
        times: Some((at("2026-12-15T10:00:00Z"), at("2026-12-15T10:45:00Z"))),
        ..Changes::default()
    };
    pending::queue_edit(&lock(&store), &target, changes).unwrap();
    let url = format!("{}{href}", rig_url());
    rig_edit(&url, &server);
    let theirs = rig_get(&url).unwrap();

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    assert_eq!(rig_get(&url).unwrap(), theirs);
    let changes = lock(&store).pending_changes().unwrap();
    assert!(
        matches!(&changes[0].state, ChangeState::Conflict(reason) if reason == pending::EDIT_NO_LONGER_APPLIES),
        "{changes:?}"
    );
}

#[test]
fn a_move_of_an_event_the_server_made_all_day_is_a_conflict() {
    a_move_that_no_longer_applies("allday", |body| {
        body.replace("DTSTART:20261214T090000Z", "DTSTART;VALUE=DATE:20261214")
            .replace("DTEND:20261214T091500Z", "DTEND;VALUE=DATE:20261215")
    });
}

#[test]
fn a_move_replays_as_a_series_shift_onto_a_server_made_series() {
    // Scope "all" on a Series: the queued times become the shifted
    // Primary's DTSTART/DTEND, and the server's RRULE rides along.
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "series");
    let href = seeded(&store, id, &scratch.href, "a.ics", &event("a@tca"));
    let target = target(scratch.cal, &href);
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    let changes = Changes {
        times: Some((at("2026-12-15T10:00:00Z"), at("2026-12-15T10:45:00Z"))),
        ..Changes::default()
    };
    pending::queue_edit(&lock(&store), &target, changes).unwrap();
    rig_edit(&format!("{}{href}", rig_url()), |body| {
        body.replace("END:VEVENT", "RRULE:FREQ=WEEKLY\r\nEND:VEVENT")
    });

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    for line in [
        "DTSTART:20261215T100000Z",
        "DTEND:20261215T104500Z",
        "RRULE:FREQ=WEEKLY",
    ] {
        assert!(on_server.contains(line), "{line} in {on_server}");
    }
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_retitle_replays_onto_a_concurrent_server_edit() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "concurrent");
    let href = seeded(&store, id, &scratch.href, "a.ics", &event("a@tca"));
    let target = target(scratch.cal, &href);
    pending::queue_retitle(&lock(&store), &target, "Mine").unwrap();

    // Another client renames it and adds a room meanwhile: the replay
    // lands on their copy, keeps their room, and its own summary wins —
    // no Conflict, because the intent still applies.
    rig_edit(&format!("{}{href}", rig_url()), |body| {
        body.replace("SUMMARY:Synced", "SUMMARY:Theirs")
            .replace("END:VEVENT", "LOCATION:Theirs room\r\nEND:VEVENT")
    });

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    assert!(on_server.contains("SUMMARY:Mine"), "{on_server}");
    assert!(on_server.contains("LOCATION:Theirs room"), "{on_server}");
}

#[test]
fn an_edit_to_a_server_deleted_event_conflicts_and_can_be_restored() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "gone");
    let href = seeded(&store, id, &scratch.href, "a.ics", &event("a@tca"));
    let target = target(scratch.cal, &href);
    let change = pending::queue_retitle(&lock(&store), &target, "Mine").unwrap();

    rig_delete(&format!("{}{href}", rig_url()));
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].id, change);
    assert_eq!(
        changes[0].state,
        ChangeState::Conflict(pending::EVENT_GONE.into())
    );
    assert!(
        summaries(&store).is_empty(),
        "the deletion stands in the view"
    );

    // "Restore with my change": a new row, same UID, at a fresh href.
    let restored_href = format!("{}restored.ics", scratch.href);
    let created = pending::resolve_restore(&mut lock(&store), change, &restored_href).unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let on_server = rig_get(&format!("{}{restored_href}", rig_url())).unwrap();
    assert!(on_server.contains("SUMMARY:Mine"), "{on_server}");
    assert!(on_server.contains("UID:a@tca"), "{on_server}");
    assert_eq!(summaries(&store), ["Mine"]);
    let _ = created;
}

#[test]
fn a_delete_that_races_a_server_edit_conflicts_until_told_to_delete_anyway() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "race");
    let href = seeded(&store, id, &scratch.href, "a.ics", &event("a@tca"));
    let change = pending::queue_delete(&mut lock(&store), &target(scratch.cal, &href), false)
        .unwrap()
        .unwrap();

    rig_edit(&format!("{}{href}", rig_url()), |body| {
        body.replace("SUMMARY:Synced", "SUMMARY:Edited meanwhile")
    });
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].state,
        ChangeState::Conflict(pending::DELETE_RACES_EDIT.into())
    );
    assert!(
        rig_get(&format!("{}{href}", rig_url())).is_some(),
        "still there"
    );

    pending::resolve_delete_anyway(&lock(&store), change).unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    assert!(
        rig_get(&format!("{}{href}", rig_url())).is_none(),
        "deleted anyway"
    );
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    assert!(summaries(&store).is_empty());
}

#[test]
fn an_invitation_delete_replays_as_a_resource_delete_not_a_reply() {
    let body: &'static str = Box::leak(INVITATION.into());
    let (base, requests, extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "DELETE",
            path: "/cal/a.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .set_account_user_addresses(creds.account, &["me@example.com".into()])
        .unwrap();
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), body.as_bytes())
        .unwrap();
    let id = contract::OccurrenceId {
        calendar_id: cal.raw(),
        uid: "invite@tca".into(),
        recurrence_id: None,
    };
    contract::delete_event(&mut lock(&store), &id, contract::Scope::All, "UTC").unwrap();
    let intent = lock(&store).pending_changes().unwrap()[0].intent.clone();
    assert_eq!(intent["theirs"], true, "{intent}");

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the fake served its exchanges");
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(seen[0].starts_with("GET /cal/a.ics"), "{}", seen[0]);
    // The whole resource goes: no PUT rewriting the Invitation (a Reply's
    // PARTSTAT) ever reached the server.
    assert!(seen[1].starts_with("DELETE /cal/a.ics"), "{}", seen[1]);
    assert!(
        extra
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "no request after the DELETE"
    );
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

/// [`INVITATION`] with the user as its organizer.
fn hosted() -> String {
    INVITATION
        .replace("boss@example.org", "me@example.com")
        .replace(
            "RSVP=TRUE:mailto:me@example.com",
            "RSVP=TRUE:mailto:guest@example.org",
        )
}

#[test]
fn an_edit_of_a_meeting_pushes_only_while_the_user_organizes_it() {
    for (served, lands) in [(hosted(), true), (INVITATION.to_owned(), false)] {
        let served: &'static str = Box::leak(served.into());
        let mut script = vec![Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: served,
            headers: vec![("ETag", "\"1\"")],
        }];
        if lands {
            script.push(Exchange {
                method: "PUT",
                path: "/cal/a.ics",
                status: "204 No Content",
                body: "",
                headers: vec![],
            });
            script.push(Exchange {
                method: "GET",
                path: "/cal/a.ics",
                status: "200 OK",
                body: Box::leak(hosted().replace("SUMMARY:", "SUMMARY:Moved ").into()),
                headers: vec![("ETag", "\"2\"")],
            });
        }
        let (base, requests, extra, _guard) = scripted(script);
        let (_dir, store, creds, cal) = fake_store(&base);
        lock(&store)
            .set_account_user_addresses(creds.account, &["me@example.com".into()])
            .unwrap();
        lock(&store)
            .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), hosted().as_bytes())
            .unwrap();
        pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();

        let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        if lands {
            assert_eq!((report.pushed, report.conflicts), (1, 0));
            assert!(seen[1].contains("SUMMARY:Mine"), "{}", seen[1]);
            assert!(
                seen[1]
                    .contains("ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:guest@example.org")
            );
        } else {
            assert_eq!((report.pushed, report.conflicts), (0, 1));
            assert!(matches!(
                &lock(&store).pending_changes().unwrap()[0].state,
                ChangeState::Conflict(reason) if reason == pending::READ_ONLY
            ));
        }
        assert!(extra.try_recv().is_err());
    }
}

#[test]
fn a_delete_of_another_organizers_meeting_conflicts_when_the_copy_no_longer_is_one() {
    for (name, served, reason) in [
        (
            "organized by me",
            INVITATION.replace(
                "ORGANIZER:mailto:boss@example.org",
                "ORGANIZER:mailto:me@example.com",
            ),
            pending::READ_ONLY,
        ),
        (
            "no attendees",
            INVITATION.replace(
                "ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@example.com\r\n",
                "",
            ),
            pending::READ_ONLY,
        ),
        (
            "unreadable",
            "not a calendar at all".into(),
            pending::UNREADABLE_COPY,
        ),
    ] {
        let served: &'static str = Box::leak(served.into());
        let (base, _requests, extra, _guard) = scripted(vec![Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: served,
            headers: vec![("ETag", "\"1\"")],
        }]);
        let (_dir, store, creds, cal) = fake_store(&base);
        lock(&store)
            .set_account_user_addresses(creds.account, &["me@example.com".into()])
            .unwrap();
        lock(&store)
            .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), INVITATION.as_bytes())
            .unwrap();
        pending::queue_delete(&mut lock(&store), &target(cal, "/cal/a.ics"), true).unwrap();

        let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
        assert_eq!((report.pushed, report.conflicts), (0, 1), "{name}");
        let changes = lock(&store).pending_changes().unwrap();
        assert!(
            matches!(&changes[0].state, ChangeState::Conflict(found) if found == reason),
            "{name}: {changes:?}"
        );
        assert!(
            extra
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "{name}: no DELETE was attempted"
        );
    }
}

#[test]
fn a_delete_of_a_meeting_that_names_me_nowhere_reaches_the_server() {
    let theirs = INVITATION.replace("mailto:me@example.com", "mailto:other@example.com");
    let meeting = Meeting::new(
        &theirs,
        vec![
            answer("GET", "/cal/a.ics", "200 OK", &theirs, Some("\"1\"")),
            answer("DELETE", "/cal/a.ics", "204 No Content", "", None),
        ],
    );
    pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), true).unwrap();
    assert_eq!(meeting.push().pushed, 1);
    meeting.requests();
    assert!(lock(&meeting.store).pending_changes().unwrap().is_empty());
}

/// Someone else's Series with one Occurrence the user organizes: still
/// another organizer's meeting, as every component counts (ADR 0024).
#[test]
fn a_meeting_with_mixed_organizers_is_deleted_unless_it_changed_on_the_server() {
    let part = |organizer: &str, times: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:invite@tca\r\nDTSTAMP:20260901T000000Z\r\n{times}\
             SUMMARY:Planning\r\nORGANIZER:mailto:{organizer}\r\n\
             ATTENDEE:mailto:other@example.org\r\nEND:VEVENT\r\n"
        )
    };
    let mixed = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{}{}END:VCALENDAR\r\n",
        part(
            "boss@example.org",
            "DTSTART:20260907T090000Z\r\nDTEND:20260907T100000Z\r\n\
             RRULE:FREQ=WEEKLY;COUNT=3\r\n",
        ),
        part(
            "me@example.com",
            "RECURRENCE-ID:20260914T090000Z\r\n\
             DTSTART:20260914T110000Z\r\nDTEND:20260914T120000Z\r\n",
        ),
    );
    for (etag, conflict) in [("\"1\"", None), ("\"2\"", Some(pending::DELETE_RACES_EDIT))] {
        let mut script = vec![answer("GET", "/cal/a.ics", "200 OK", &mixed, Some(etag))];
        if conflict.is_none() {
            script.push(answer("DELETE", "/cal/a.ics", "204 No Content", "", None));
        }
        let meeting = Meeting::new(&mixed, script);
        let id = contract::OccurrenceId {
            calendar_id: meeting.cal.raw(),
            uid: "invite@tca".into(),
            recurrence_id: Some("20260914T090000Z".into()),
        };
        contract::delete_event(&mut lock(&meeting.store), &id, contract::Scope::All, "UTC")
            .unwrap();
        meeting.push();
        meeting.requests();
        match conflict {
            None => assert!(lock(&meeting.store).pending_changes().unwrap().is_empty()),
            Some(reason) => {
                assert_eq!(meeting.only_state(), ChangeState::Conflict(reason.into()));
            }
        }
    }
}

#[test]
fn delete_anyway_keeps_the_ownership_guard() {
    let (_dir, store) = rig();
    let id = account(&store);
    let cal = lock(&store).add_calendar(id, "/cal/", "Fake").unwrap();
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), INVITATION.as_bytes())
        .unwrap();
    let change = pending::queue_delete(&mut lock(&store), &target(cal, "/cal/a.ics"), true)
        .unwrap()
        .unwrap();
    pending::resolve_delete_anyway(&lock(&store), change).unwrap();

    let intent = lock(&store).pending_changes().unwrap()[0].intent.clone();
    assert_eq!(intent["force"], true, "{intent}");
    // Forcing the race never forces a delete onto an Event that stopped
    // being another organizer's: the replay still checks it.
    assert_eq!(intent["theirs"], true, "{intent}");
}

/// A 403 on the delete of another organizer's meeting is about that meeting,
/// not the Calendar losing write access: what else is queued there goes on.
#[test]
fn a_refused_delete_of_another_organizers_meeting_leaves_other_changes_alone() {
    let foreign = INVITATION.replace("mailto:me@example.com", "mailto:other@example.com");
    for theirs in [INVITATION, foreign.as_str()] {
        let meeting = Meeting::new(
            theirs,
            vec![
                answer("GET", "/cal/a.ics", "200 OK", theirs, Some("\"1\"")),
                answer("DELETE", "/cal/a.ics", "403 Forbidden", "", None),
                answer("GET", "/cal/b.ics", "404 Not Found", "", None),
            ],
        );
        lock(&meeting.store)
            .record_server_copy(
                meeting.cal,
                "/cal/b.ics",
                Some("\"1\""),
                FAKE_EVENT.replace("a@tca", "b@tca").as_bytes(),
            )
            .unwrap();
        pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), true).unwrap();
        pending::queue_delete(
            &mut lock(&meeting.store),
            &target(meeting.cal, "/cal/b.ics"),
            false,
        )
        .unwrap();

        let report = meeting.push();
        assert_eq!(
            (report.pushed, report.conflicts, report.reverted),
            (1, 1, 0),
            "{report:?}"
        );
        meeting.requests();
        assert_eq!(
            meeting.only_state(),
            ChangeState::Conflict(pending::rejected(403))
        );
    }
}

#[test]
fn a_created_event_pushes_its_local_row() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "create");
    Sync::new()
        .sync_account(&store, &creds(id), now(), false)
        .unwrap();
    let href = format!("{}fresh.ics", scratch.href);
    pending::queue_create(&mut lock(&store), scratch.cal, &href, &event("fresh@tca")).unwrap();

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!(report.pushed, 1);
    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    assert!(on_server.contains("UID:fresh@tca"), "{on_server}");
    let stored = lock(&store)
        .server_copy(scratch.cal, &href)
        .unwrap()
        .unwrap();
    assert!(stored.etag.is_some());
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_reply_pushes_its_partstat_and_a_gone_invitation_drops_it_silently() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "reply");
    let href = seeded(
        &store,
        id,
        &scratch.href,
        "invite.ics",
        INVITATION.as_bytes(),
    );
    let target = target(scratch.cal, &href);
    pending::queue_reply(
        &lock(&store),
        &target,
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    assert!(
        on_server.contains("PARTSTAT=ACCEPTED"),
        "the Reply landed: {on_server}"
    );

    // The Invitation is cancelled on the server while a newer Reply waits:
    // no answer is owed any more, so the intent drops with no Conflict.
    pending::queue_reply(
        &lock(&store),
        &target,
        "invite@tca",
        "mailto:me@example.com",
        "DECLINED",
    )
    .unwrap();
    rig_delete(&format!("{}{href}", rig_url()));
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

/// Issue #567: a Reply's own push tells nothing, but an organizer's change
/// it finds on the server is told, once, though the push stored it first.
fn places(notice: &InvitationNotice) -> (Option<&str>, Option<&str>) {
    let place = notice.changes[0].location.as_ref().unwrap();
    (place.from.as_deref(), place.to.as_deref())
}

#[test]
fn a_moved_invitation_is_told_whether_the_push_or_the_pull_finds_it() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "moved");
    let url = format!("{}{}invite.ics", rig_url(), scratch.href);
    let sync = || Sync::new().sync_account(&store, &creds(id), now(), false);
    let told = || take_invitation_notices(&lock(&store), "UTC", now()).unwrap();
    let reply = |partstat| {
        pending::queue_reply(
            &lock(&store),
            &target(scratch.cal, &format!("{}invite.ics", scratch.href)),
            "invite@tca",
            "mailto:me@example.com",
            partstat,
        )
        .unwrap()
    };
    rig_put(&url, INVITATION.as_bytes());
    sync().unwrap();
    assert_eq!(told(), [], "the first sync");
    // The first sync asked the rig, which knows no address of the user's.
    lock(&store)
        .set_account_user_addresses(id, &["me@example.com".into()])
        .unwrap();

    reply("ACCEPTED");
    sync().unwrap();
    assert_eq!(told(), [], "the user's own Reply");

    rig_edit(&url, |raw| {
        raw.replace("SUMMARY:", "LOCATION:Room 1\r\nSUMMARY:")
    });
    sync().unwrap();
    assert_eq!(places(&told()[0]), (None, Some("Room 1")));

    reply("DECLINED");
    rig_edit(&url, |raw| raw.replace("Room 1", "Room 2"));
    sync().unwrap();
    let notices = told();
    assert_eq!(notices.len(), 1);
    assert_eq!(places(&notices[0]), (Some("Room 1"), Some("Room 2")));
    assert!(rig_get(&url).unwrap().contains("PARTSTAT=DECLINED"));
}

/// Issue #579: "this and following" leaves the old Series shortened and a new
/// one linked to it. One sync brings both, and the new one is told as moved;
/// a Calendar's first sync tells nothing.
#[test]
fn a_moved_split_off_series_is_told_by_the_sync_that_brings_both_halves() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "cutoff");
    let url = |name: &str| format!("{}{}{name}.ics", rig_url(), scratch.href);
    let sync = || Sync::new().sync_account(&store, &creds(id), now(), false);
    let told = || take_invitation_notices(&lock(&store), "UTC", now()).unwrap();
    let known_as = || {
        lock(&store)
            .set_account_user_addresses(id, &["me@example.com".into()])
            .unwrap()
    };
    let series = |uid: &str, sibling: &str, rule: &str, day: &str, hour: &str| {
        INVITATION
            .replace(
                "UID:invite@tca",
                &format!("UID:{uid}{sibling}\r\nRRULE:{rule}"),
            )
            .replace("20261214T09", &format!("{day}T{hour}"))
    };
    let link = |uid: &str| format!("\r\nRELATED-TO;RELTYPE=SIBLING:{uid}");
    let whole = series("old@tca", "", "FREQ=WEEKLY", "20261214", "09");
    rig_put(&url("old"), whole.as_bytes());
    sync().unwrap();
    known_as();
    assert_eq!(told(), []);

    let head = series(
        "old@tca",
        &link("new@tca"),
        "FREQ=WEEKLY;UNTIL=20270104T085959Z",
        "20261214",
        "09",
    );
    let tail = series("new@tca", &link("old@tca"), "FREQ=WEEKLY", "20270104", "11");
    rig_edit(&url("old"), |_| head.clone());
    rig_put(&url("new"), tail.as_bytes());
    sync().unwrap();
    let notices = told();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id.uid, "new@tca");
    let time = notices[0].changes[0].time.as_ref().unwrap();
    let starts = [&time.from, &time.to].map(|span| match &span.start {
        Moment::Timed(at) => at.local.as_str(),
        Moment::Date(day) => day,
    });
    assert_eq!(starts, ["2027-01-04T09:00:00", "2027-01-04T11:00:00"]);
}

#[test]
fn a_reply_to_an_invitation_replaced_at_its_href_is_dropped_without_a_put() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "replaced");
    let href = seeded(
        &store,
        id,
        &scratch.href,
        "invite.ics",
        INVITATION.as_bytes(),
    );
    let target = target(scratch.cal, &href);
    pending::queue_reply(
        &lock(&store),
        &target,
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();

    // The server reuses the href for another Invitation naming the same
    // attendee: a fresh ETag proves the copy is current, not that it is
    // the Event the user answered. (Radicale refuses a UID change by PUT,
    // so the resource is deleted and recreated.)
    let replacement = INVITATION.replace("UID:invite@tca", "UID:other@tca");
    let url = format!("{}{href}", rig_url());
    rig_delete(&url);
    rig_put(&url, replacement.as_bytes());

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    assert!(on_server.contains("UID:other@tca"), "{on_server}");
    assert!(
        on_server.contains("PARTSTAT=NEEDS-ACTION"),
        "the answer was not applied to the replacement: {on_server}"
    );
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

/// The Invitation with its answer stored and a server delivery report.
fn answered_invitation(status: &str) -> String {
    INVITATION
        .replace(
            "ORGANIZER:mailto:boss@example.org",
            &format!("ORGANIZER;SCHEDULE-STATUS={status}:mailto:boss@example.org"),
        )
        .replace(
            "ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@example.com",
            "ATTENDEE;PARTSTAT=ACCEPTED;RSVP=TRUE:mailto:me@example.com",
        )
}

#[test]
fn retrying_a_stored_reply_forces_the_server_to_send_it_again() {
    let failed: &'static str = Box::leak(answered_invitation("5.1").into());
    let sent: &'static str = Box::leak(answered_invitation("1.1").into());
    let (base, requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: failed,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/a.ics",
            status: "204 No Content",
            body: "",
            headers: vec![("ETag", "\"2\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: sent,
            headers: vec![("ETag", "\"2\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), failed.as_bytes())
        .unwrap();
    pending::queue_reply_resend(
        &lock(&store),
        &target(cal, "/cal/a.ics"),
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the fake served its exchanges");
    assert!(seen[1].starts_with("PUT /cal/a.ics"), "{}", seen[1]);
    // The unchanged PARTSTAT alone would send no REPLY: the parameter asks.
    assert!(seen[1].contains("SCHEDULE-FORCE-SEND=REPLY"), "{}", seen[1]);
    // A delivery instruction, never part of the canonical copy.
    let stored = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    let raw = String::from_utf8(stored.raw).unwrap().replace("\r\n ", "");
    assert!(!raw.contains("SCHEDULE-FORCE-SEND"), "{raw}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_resend_the_server_does_not_send_is_reported_failed() {
    let failed: &'static str = Box::leak(answered_invitation("5.1").into());
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: failed,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/a.ics",
            status: "204 No Content",
            body: "",
            headers: vec![("ETag", "\"2\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: failed,
            headers: vec![("ETag", "\"2\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), failed.as_bytes())
        .unwrap();
    pending::queue_reply_resend(
        &lock(&store),
        &target(cal, "/cal/a.ics"),
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    let changes = lock(&store).pending_changes().unwrap();
    // The same failure came back: the server did not resend, so the Reply is
    // not silently reported as sent.
    assert!(
        matches!(&changes[0].state, ChangeState::Conflict(reason) if reason == pending::REPLY_NOT_RESENT),
        "{changes:?}"
    );
}

#[test]
fn a_split_truncates_first_then_creates_the_new_series() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "split");
    let href = seeded(&store, id, &scratch.href, "series.ics", SERIES.as_bytes());
    let tail_href = format!("{}tail.ics", scratch.href);
    pending::queue_split(
        &mut lock(&store),
        &target(scratch.cal, &href),
        "20270126T090000",
        "tail@tca",
        &tail_href,
        None,
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));

    let old = rig_get(&format!("{}{href}", rig_url())).unwrap();
    assert!(
        old.contains("UNTIL=20270119T090000Z"),
        "truncate landed: {old}"
    );
    let tail = rig_get(&format!("{}{tail_href}", rig_url())).unwrap();
    assert!(
        tail.contains("UID:tail@tca"),
        "the new Series landed: {tail}"
    );
    let new = EventResource::parse(tail.as_bytes()).unwrap();
    let window = "2027-01-01T00:00:00Z".parse::<Timestamp>().unwrap()
        .."2027-03-01T00:00:00Z".parse::<Timestamp>().unwrap();
    let starts: Vec<_> = new
        .occurrences(window.clone(), &TimeZone::UTC)
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(
        starts,
        [
            "2027-01-26T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-02T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-09T09:00:00Z".parse::<Timestamp>().unwrap(),
        ],
        "Jan 26, Feb 2 and 9 travel — COUNT=6 ends the series at Feb 9"
    );
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    // The local view agrees with the server, occurrence for occurrence:
    // the Jan 12 Override at 10:30, then the tail from Jan 26.
    let local_starts: Vec<_> = lock(&store)
        .occurrences(window.clone(), &TimeZone::UTC)
        .unwrap()
        .into_iter()
        .map(|stored| match stored.occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(
        local_starts,
        [
            "2027-01-05T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-01-12T10:30:00Z".parse::<Timestamp>().unwrap(),
            "2027-01-26T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-02T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-09T09:00:00Z".parse::<Timestamp>().unwrap(),
        ]
    );
}

// The answers no rig gives, through a scripted fake.

struct Exchange {
    method: &'static str,
    path: &'static str,
    status: &'static str,
    body: &'static str,
    headers: Vec<(&'static str, &'static str)>,
}

fn scripted(
    exchanges: Vec<Exchange>,
) -> (
    String,
    std::sync::mpsc::Receiver<Vec<String>>,
    std::sync::mpsc::Receiver<String>,
    support::Handle,
) {
    use std::{sync::mpsc, thread};

    let count = exchanges.len();
    let (extra_requests, received_extra) = mpsc::channel();
    let server = Http::serve_with(move |exchange| {
        let index = exchange.index();
        let Some(scripted) = exchanges.get(index) else {
            let _ = extra_requests.send(exchange.request().line().to_owned());
            return Some(Reply::new(500, ""));
        };
        let line = exchange.request().line().to_owned();
        assert!(
            line.starts_with(&format!("{} {} ", scripted.method, scripted.path)),
            "expected {} {}, got {line}",
            scripted.method,
            scripted.path
        );
        let status = scripted
            .status
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let mut reply = Reply::new(status, scripted.body);
        for (name, value) in &scripted.headers {
            reply = reply.header(*name, *value);
        }
        Some(reply)
    });
    let base = server.url();
    let (sent_requests, received_requests) = mpsc::channel();
    let requests = server.clone();
    thread::spawn(move || {
        let seen = (0..count)
            .map(|_| requests.recv().raw().to_owned())
            .collect::<Vec<_>>();
        let _ = sent_requests.send(seen);
    });
    (base, received_requests, received_extra, server)
}

/// One step of a threaded fake: assert the request line starts with
/// `expect`, optionally hold the response until the test releases it
/// (signalling on the way), then answer `status` with `body`.
struct HeldStep {
    expect: &'static str,
    status: &'static str,
    body: String,
    etag: &'static str,
    hold: bool,
}

fn held_step(
    expect: &'static str,
    status: &'static str,
    body: &str,
    etag: &'static str,
) -> HeldStep {
    HeldStep {
        expect,
        status,
        body: body.to_owned(),
        etag,
        hold: false,
    }
}

/// A fake server for overlapping-push tests: requests are served in
/// order from `steps`, each on its own thread, so a held step can let
/// a second push run to completion while the first is mid-flight.
fn threaded_fake(steps: Vec<HeldStep>) -> (String, support::Handle) {
    let routes = steps.into_iter().map(|step| {
        let (method, path) = step.expect.split_once(' ').unwrap();
        let status = step
            .status
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let route = Route::new(method, path, status, step.body).header("ETag", step.etag);
        if step.hold { route.held() } else { route }
    });
    let server = Http::serve(routes);
    (server.url(), server)
}

/// A second handle on the store's file, the way another process would
/// open it. Push claims and the per-Calendar sync lock (issue #78) live
/// in one Store, so a push through this handle can still overlap one
/// through the first: the case the revision-scoped outcomes keep
/// defending against.
fn other_process(dir: &tempfile::TempDir) -> Mutex<Store> {
    Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap())
}

fn fake_store(base: &str) -> (tempfile::TempDir, Mutex<Store>, Credentials, CalendarId) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account_id = store
        .add_account(&NewAccount {
            base_url: base.into(),
            username: "me".into(),
            email_address: "Fake".into(),
        })
        .unwrap();
    let cal = store.add_calendar(account_id, "/cal/", "Fake").unwrap();
    store
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), &event("a@tca"))
        .unwrap();
    let creds = Credentials {
        account: account_id,
        base_url: base.into(),
        username: "me".into(),
        password: "secret".into(),
    };
    (dir, Mutex::new(store), creds, cal)
}

/// A Store with the fake event at `/cal/a.ics` and a Move of it into
/// `/cal2/a.ics` queued.
fn move_store(
    base: &str,
) -> (
    tempfile::TempDir,
    Mutex<Store>,
    Credentials,
    CalendarId,
    CalendarId,
    tca_core::store::ChangeId,
) {
    let (dir, store, creds, source) = fake_store(base);
    let target_calendar = lock(&store)
        .add_calendar(creds.account, "/cal2/", "Target")
        .unwrap();
    let change = pending::queue_move(
        &mut lock(&store),
        &target(source, "/cal/a.ics"),
        target_calendar,
        "/cal2/a.ics",
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();
    (dir, store, creds, source, target_calendar, change)
}

fn set_move_phase(
    store: &Mutex<Store>,
    change: tca_core::store::ChangeId,
    target_calendar: CalendarId,
    phase: tca_core::intent::SplitPhase,
    base_etag: Option<&str>,
) {
    let intent = tca_core::intent::Intent::Move {
        calendar_id: target_calendar.raw(),
        href: "/cal2/a.ics".into(),
        uid: "a@tca".into(),
        phase,
        base_etag: base_etag.map(str::to_owned),
        await_create: false,
        changes: None,
        back: None,
    };
    assert!(
        lock(store)
            .set_intent_checked(change, &intent.to_stored().1)
            .unwrap()
    );
}

fn stored_move_phase(
    store: &Mutex<Store>,
    change: tca_core::store::ChangeId,
) -> tca_core::intent::SplitPhase {
    let changes = lock(store).pending_changes().unwrap();
    let stored = changes
        .iter()
        .find(|candidate| candidate.id == change)
        .unwrap();
    match tca_core::intent::Intent::from_stored(&stored.kind, &stored.intent) {
        Some(tca_core::intent::Intent::Move { phase, .. }) => phase,
        other => panic!("not a stored Move intent: {other:?}"),
    }
}

const FAKE_EVENT: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T090000Z\r\nDTEND:20261214T091500Z\r\n\
SUMMARY:Synced\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

#[test]
fn a_forbidden_write_reverts_the_calendars_pending_changes_with_a_notice() {
    let body: &'static str = Box::leak(FAKE_EVENT.into());
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/a.ics",
            status: "403 Forbidden",
            body: "",
            headers: vec![],
        },
        // Still readable, so the refusal means the Calendar is Read-only.
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: "<d:multistatus xmlns:d=\"DAV:\"/>",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let change = pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.reverted), (0, 1));
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].id, change);
    assert_eq!(changes[0].state, ChangeState::Reverted);
    // The reverted change stands as the server copy again...
    let window = "2026-12-01T00:00:00Z".parse::<Timestamp>().unwrap()
        .."2027-01-01T00:00:00Z".parse::<Timestamp>().unwrap();
    let found = lock(&store).occurrences(window, &TimeZone::UTC).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].occurrence.summary, "Synced");
    assert!(!found[0].pending && !found[0].conflict);
    // ...and its row is the count notice, until dismissed.
    assert_eq!(
        lock(&store).change_counts(creds.account).unwrap().reverted,
        1
    );
    assert_eq!(lock(&store).dismiss_reverted(cal).unwrap(), 1);
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

/// How many push attempts the log would show.
fn attempts_recorded(records: &[tca_core::logging::Record]) -> usize {
    let attempted = tca_core::logging::Field::Kind("attempted");
    records
        .iter()
        .filter(|record| record.fields.contains(&attempted))
        .count()
}

#[test]
fn a_failed_push_backs_off_and_is_not_retried_before_its_time() {
    let (base, requests, extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "500 Internal Server Error",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();

    let at = now();
    let (report, records) =
        tca_core::logging::capture(|| Sync::new().push_pending(&store, &creds, at));
    let report = report.unwrap();
    assert_eq!(attempts_recorded(&records), 1);
    assert_eq!((report.pushed, report.deferred), (0, 1));
    let change = &lock(&store).pending_changes().unwrap()[0];
    assert_eq!(change.attempts, 1);
    assert_eq!(
        change.next_attempt_at.unwrap().as_second() - at.as_second(),
        30,
        "the first backoff is 30 s"
    );

    // Before its time the change is deferred without touching the server:
    // the fake has no second exchange to answer with, and its tracker
    // proves exactly one request ever arrived.
    let (report, records) =
        tca_core::logging::capture(|| Sync::new().push_pending(&store, &creds, at));
    let report = report.unwrap();
    assert_eq!(attempts_recorded(&records), 0, "not tried, so not recorded");
    assert_eq!((report.pushed, report.deferred), (0, 1));
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the fake served its one exchange");
    assert_eq!(seen.len(), 1, "{seen:?}");
    // The seen channel only carries scripted exchanges; a retry would
    // land on the extra channel instead — it must stay empty.
    assert!(
        extra
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "no request reached the fake after the script ran out"
    );
}

#[test]
fn a_refused_login_mid_push_marks_needs_login_and_queues_on() {
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "401 Unauthorized",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();

    assert!(matches!(
        Sync::new().push_pending(&store, &creds, now()),
        Err(SyncError::Unauthorized)
    ));
    assert!(lock(&store).accounts().unwrap()[0].needs_login);
    // The intent stays queued for after the next login.
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].state, ChangeState::Pending);
}

#[test]
fn a_split_whose_truncate_keeps_losing_its_race_conflicts_without_writing() {
    let exchange = |etag: &'static str, status: &'static str| Exchange {
        method: if status == "412 Precondition Failed" {
            "PUT"
        } else {
            "GET"
        },
        path: "/cal/series.ics",
        status,
        body: if status == "412 Precondition Failed" {
            ""
        } else {
            SERIES
        },
        headers: if status == "412 Precondition Failed" {
            vec![]
        } else {
            vec![("ETag", etag)]
        },
    };
    let (base, requests, extra, _guard) = scripted(vec![
        exchange("\"1\"", "200 OK"),
        exchange("", "412 Precondition Failed"),
        exchange("\"2\"", "200 OK"),
        exchange("", "412 Precondition Failed"),
        exchange("\"3\"", "200 OK"),
        exchange("", "412 Precondition Failed"),
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    let change = pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    // Three lost races on the truncate: neither write went out (the fake
    // saw no create), and the Split waits for the user as a Conflict.
    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].state,
        ChangeState::Conflict(pending::SPLIT_RACED.into())
    );
    // Every scripted exchange was consumed: three full fetch-replay
    // rounds happened (not a Conflict after the first 412), and the
    // sixth request is the third PUT — no create ever went out.
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the fake served every exchange");
    assert_eq!(seen.len(), 6, "{seen:?}");
    assert!(seen[5].starts_with("PUT /cal/series.ics"), "{seen:?}");
    // And nothing at all after the final 412: the listener stayed up
    // past the script, so a tail PUT would have been recorded here.
    assert!(
        extra
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "no request followed the final 412"
    );

    // Every PUT was definitively rejected (412): nothing landed, the
    // phase cleared, and discarding the Split is available again — the
    // tail row goes with the intent, the head copy stands untouched.
    pending::discard_change(&mut lock(&store), change).unwrap();
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    assert!(
        lock(&store)
            .server_copy(cal, "/cal/tail.ics")
            .unwrap()
            .is_none()
    );
    let head = lock(&store)
        .server_copy(cal, "/cal/series.ics")
        .unwrap()
        .unwrap();
    assert!(!head.deleted);
    assert_eq!(head.raw, SERIES.as_bytes());
}

#[test]
fn a_delete_whose_etag_cannot_be_compared_conflicts_instead_of_winning() {
    // The stored copy carries ETag "1"; the fresh fetch answers with none
    // (Nextcloud drops it on rewrite). Nothing proves the copy did not
    // move, so the delete must not win silently — and no DELETE is sent:
    // the fake has no second exchange to answer one with.
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "200 OK",
        body: FAKE_EVENT,
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_delete(&mut lock(&store), &target(cal, "/cal/a.ics"), false)
        .unwrap()
        .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].state,
        ChangeState::Conflict(pending::DELETE_RACES_EDIT.into())
    );
}

#[test]
fn a_deferred_split_blocks_its_tail_from_later_intents() {
    // Head retitle backs off (500); the following Split defers behind
    // it; a retitle of the Split's not-yet-created tail must defer too,
    // never push against a resource that does not exist yet.
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/series.ics",
        status: "500 Internal Server Error",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    let head = target(cal, "/cal/series.ics");
    pending::queue_retitle(&lock(&store), &head, "First").unwrap();
    pending::queue_split(
        &mut lock(&store),
        &head,
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();
    let tail_change =
        pending::queue_retitle(&lock(&store), &target(cal, "/cal/tail.ics"), "Tail edit").unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 3)
    );
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 3);
    assert!(changes.iter().all(|c| c.state == ChangeState::Pending));
    assert_eq!(changes[0].attempts, 1, "the head retitle was tried");
    let tail = changes.iter().find(|c| c.id == tail_change).unwrap();
    assert_eq!(tail.attempts, 0, "the tail edit was never attempted");
}

#[test]
fn a_push_without_a_validator_defers_and_says_so() {
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "200 OK",
        body: FAKE_EVENT,
        headers: vec![], // no ETag: no safe If-Match write exists
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 0));
    assert_eq!(report.deferred, 1);
    assert_eq!(
        report.no_validator, 1,
        "the reason is reported, not just deferred"
    );
    assert_eq!(lock(&store).pending_changes().unwrap()[0].attempts, 1);
}

#[test]
fn a_truncate_whose_answer_was_lost_is_still_recorded_before_the_put() {
    // The truncate PUT lands; its follow-up GET answers 500. The phase
    // was persisted before the PUT went out, so the Split is protected
    // from discard even though no confirmation came back.
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: SERIES,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/series.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "500 Internal Server Error",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    let change = pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 1)
    );
    let intent = lock(&store).pending_changes().unwrap()[0].intent.clone();
    assert_eq!(
        intent["phase"], "confirmed",
        "the uncertain phase was recorded first: {intent}"
    );
    assert!(matches!(
        pending::discard_change(&mut lock(&store), change),
        Err(pending::PendingError::WrongState(_))
    ));
}

#[test]
fn a_split_retries_its_truncate_after_a_412_and_completes() {
    // First truncate PUT loses its race (412); the replay re-fetches,
    // recomposes, and the second attempt lands — then the tail creates.
    // The attempt marker from the lost race must not confuse recovery:
    // the cut still exists on the second fetch, so the Split simply
    // truncates again, confirmed by the 2xx.
    let truncated_body: &'static str = Box::leak(
        SERIES
            .replacen(
                "SUMMARY:Weekly",
                "LOCATION:Edited room\r\nSUMMARY:Weekly (edited)",
                1,
            )
            .replace(
                "RRULE:FREQ=WEEKLY;COUNT=6",
                "RRULE:FREQ=WEEKLY;UNTIL=20270119T090000Z",
            )
            .into_boxed_str(),
    );
    // The second fetch carries another client's edit (renamed, with a
    // room): the recomposed head and tail must preserve it, which the
    // recorded PUT bodies prove below.
    let edited_body: &'static str = Box::leak(
        SERIES
            .replacen(
                "SUMMARY:Weekly",
                "LOCATION:Edited room\r\nSUMMARY:Weekly (edited)",
                1,
            )
            .into_boxed_str(),
    );
    // The tail read-back represents the accepted partition itself:
    // edited Primary only — no pre-cut EXDATE, no Jan 12 Override,
    // COUNT recounted to the three Occurrences that travel.
    let tail_body: &'static str = Box::leak({
        let edited = SERIES.replacen(
            "SUMMARY:Weekly",
            "LOCATION:Edited room\r\nSUMMARY:Weekly (edited)",
            1,
        );
        let primary_end = edited.find("END:VEVENT\r\n").unwrap() + "END:VEVENT\r\n".len();
        let cal_end = edited.rfind("END:VCALENDAR").unwrap();
        format!("{}{}", &edited[..primary_end], &edited[cal_end..])
            .replace("series@tca", "tail@tca")
            .replace("DTSTART:20270105T090000Z", "DTSTART:20270126T090000Z")
            .replace("DTEND:20270105T093000Z", "DTEND:20270126T093000Z")
            .replace("RRULE:FREQ=WEEKLY;COUNT=6", "RRULE:FREQ=WEEKLY;COUNT=3")
            .replace("EXDATE:20270119T090000Z\r\n", "")
            .into_boxed_str()
    });
    let (base, requests, _extra, _guard) = scripted(vec![
        // Fetch, lose the race, re-fetch.
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: SERIES,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/series.ics",
            status: "412 Precondition Failed",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: edited_body,
            headers: vec![("ETag", "\"2\"")],
        },
        // Second attempt lands; read back the truncated head.
        Exchange {
            method: "PUT",
            path: "/cal/series.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: truncated_body,
            headers: vec![("ETag", "\"3\"")],
        },
        // Tail create + its read-back.
        Exchange {
            method: "PUT",
            path: "/cal/tail.ics",
            status: "201 Created",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/tail.ics",
            status: "200 OK",
            body: tail_body,
            headers: vec![("ETag", "\"4\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let head = lock(&store)
        .server_copy(cal, "/cal/series.ics")
        .unwrap()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&head.raw).contains("UNTIL=20270119T090000Z"),
        "the truncate landed on retry"
    );
    let tail = lock(&store)
        .server_copy(cal, "/cal/tail.ics")
        .unwrap()
        .unwrap();
    assert!(!tail.local && tail.etag.as_deref() == Some("\"4\""));
    let tail_text = String::from_utf8_lossy(&tail.raw);
    assert!(tail_text.contains("UID:tail@tca"), "{tail_text}");
    assert!(tail_text.contains("SUMMARY:Weekly (edited)"), "{tail_text}");
    assert!(tail_text.contains("LOCATION:Edited room"), "{tail_text}");
    assert!(
        tail_text.contains("DTSTART:20270126T090000Z"),
        "{tail_text}"
    );
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the fake served every exchange");
    assert_eq!(seen.len(), 7, "{seen:?}");
    // The second head PUT and the tail PUT both carry the other
    // client's edit from the re-fetch: recomposed, not replayed stale.
    assert!(seen[3].contains("SUMMARY:Weekly (edited)"), "{}", seen[3]);
    assert!(seen[3].contains("LOCATION:Edited room"), "{}", seen[3]);
    assert!(
        seen[3].contains("UNTIL=20270119T090000Z"),
        "the retried head PUT carries its bound, not the original COUNT: {}",
        seen[3]
    );
    assert!(seen[5].contains("SUMMARY:Weekly (edited)"), "{}", seen[5]);
    assert!(seen[5].contains("LOCATION:Edited room"), "{}", seen[5]);
    // Parse the outgoing tail itself: exactly the post-cut partition.
    let sent_tail_body = seen[5].split("\r\n\r\n").nth(1).expect("a PUT body");
    let sent_tail = EventResource::parse(sent_tail_body).unwrap();
    let window = "2027-01-01T00:00:00Z".parse::<Timestamp>().unwrap()
        .."2027-03-01T00:00:00Z".parse::<Timestamp>().unwrap();
    let sent_starts: Vec<_> = sent_tail
        .occurrences(window, &TimeZone::UTC)
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(
        sent_starts,
        [
            "2027-01-26T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-02T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-09T09:00:00Z".parse::<Timestamp>().unwrap(),
        ]
    );
    // Each truncate PUT carried the ETag its fetch returned.
    assert!(
        seen[1].to_lowercase().contains("if-match: \"1\""),
        "{}",
        seen[1]
    );
    assert!(
        seen[3].to_lowercase().contains("if-match: \"2\""),
        "{}",
        seen[3]
    );
}

#[test]
fn a_truncate_put_whose_response_is_lost_stays_attempted() {
    // The server reads the truncate PUT and closes without replying:
    // the write may have landed, so the phase must stay Attempted (the
    // 204-then-failed-GET case in the sibling test is Confirmed by
    // contrast — here no answer ever arrived to confirm with).
    let server = Http::serve([
        // GET round 1: the fresh head.
        Route::new("GET", "/cal/series.ics", 200, SERIES).header("ETag", "\"1\""),
        // PUT: read it fully, then vanish without answering.
        Route::drop_connection("PUT", "/cal/series.ics"),
    ]);
    let base = server.url();

    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    let change = pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 1)
    );
    let intent = lock(&store).pending_changes().unwrap()[0].intent.clone();
    assert_eq!(intent["phase"], "attempted", "{intent}");
    assert!(matches!(
        pending::discard_change(&mut lock(&store), change),
        Err(pending::PendingError::WrongState(_))
    ));
}

#[test]
fn a_412_after_a_lost_response_does_not_clear_the_uncertain_attempt() {
    // Attempt 1's response is lost (the PUT may have landed). On retry
    // the head still reads old, the new PUT loses its race (412) — that
    // rejection proves only this attempt landed nothing, so the earlier
    // uncertainty survives: when the cut then reads gone, the Split
    // conflicts with its tail preserved and discard still refused.
    let truncated_body: String = SERIES.replace(
        "RRULE:FREQ=WEEKLY;COUNT=6",
        "RRULE:FREQ=WEEKLY;UNTIL=20270119T090000Z",
    );
    let server = Http::serve([
        // Push 1: fresh head, then the PUT is read and dropped.
        Route::new("GET", "/cal/series.ics", 200, SERIES).header("ETag", "\"1\""),
        Route::drop_connection("PUT", "/cal/series.ics"),
        // Push 2: the head still reads old, the PUT loses its race, and
        // by the next fetch the first PUT has landed (cut gone).
        Route::new("GET", "/cal/series.ics", 200, SERIES).header("ETag", "\"1\""),
        Route::new("PUT", "/cal/series.ics", 412, "").header("ETag", "\"2\""),
        Route::new("GET", "/cal/series.ics", 200, truncated_body).header("ETag", "\"3\""),
    ]);
    let base = server.url();

    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    let change = pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    // Push 1: the lost response leaves the phase Attempted.
    let at = now();
    let report = Sync::new().push_pending(&store, &creds, at).unwrap();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 1)
    );
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].intent["phase"],
        "attempted"
    );

    // Push 2 (backoff elapsed): 412, then the cut reads gone. The
    // earlier uncertainty is preserved — Conflict, tail kept, no
    // discard, and crucially no tail create from an adoption guess.
    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let report = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes[0].state,
        ChangeState::Conflict(pending::OCCURRENCE_GONE.into())
    );
    assert_eq!(
        changes[0].intent["phase"], "attempted",
        "the earlier attempt stands"
    );
    assert!(
        lock(&store)
            .server_copy(cal, "/cal/tail.ics")
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        pending::discard_change(&mut lock(&store), change),
        Err(pending::PendingError::WrongState(_))
    ));
}

#[test]
fn a_cut_removed_by_another_client_after_412s_is_not_adopted() {
    // Three definitively rejected truncates clear the phase; when the
    // cut then reads gone at the same bound another client wrote, the
    // retry conflicts instead of adopting that truncate — and the
    // phase being None again, discard works.
    let truncated_body: &'static str = Box::leak(
        SERIES
            .replace(
                "RRULE:FREQ=WEEKLY;COUNT=6",
                "RRULE:FREQ=WEEKLY;UNTIL=20270119T090000Z",
            )
            .into_boxed_str(),
    );
    let round = |etag: &'static str| {
        vec![
            Exchange {
                method: "GET",
                path: "/cal/series.ics",
                status: "200 OK",
                body: SERIES,
                headers: vec![("ETag", etag)],
            },
            Exchange {
                method: "PUT",
                path: "/cal/series.ics",
                status: "412 Precondition Failed",
                body: "",
                headers: vec![],
            },
        ]
    };
    let mut exchanges = round("\"1\"");
    exchanges.extend(round("\"2\""));
    exchanges.extend(round("\"3\""));
    exchanges.push(Exchange {
        method: "GET",
        path: "/cal/series.ics",
        status: "200 OK",
        body: truncated_body,
        headers: vec![("ETag", "\"4\"")],
    });
    let (base, _requests, extra, _guard) = scripted(exchanges);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    let change = pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(report.conflicts, 1);
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].intent["phase"],
        "none",
        "definitive rejections cleared the attempt"
    );

    pending::retry_change(&lock(&store), change).unwrap();
    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].state,
        ChangeState::Conflict(pending::OCCURRENCE_GONE.into())
    );
    assert!(
        extra
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "no tail create was sent from the adopted bound"
    );
    pending::discard_change(&mut lock(&store), change).unwrap();
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_claimed_create_reconciles_before_its_delete_without_a_spurious_conflict() {
    // Push 1 claims the Create and fails (500): the claim is persisted
    // before the PUT, so the later delete queues instead of cancelling.
    // Push 2 lands the Create, then the delete reconciles against the
    // ETag it landed with — no DELETE_RACES_EDIT, no server edit raced.
    let fresh_body: &'static str = Box::leak(
        String::from_utf8(event("fresh@tca"))
            .unwrap()
            .into_boxed_str(),
    );
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "PUT",
            path: "/cal/fresh.ics",
            status: "500 Internal Server Error",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "PUT",
            path: "/cal/fresh.ics",
            status: "201 Created",
            body: "",
            headers: vec![("ETag", "\"9\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/fresh.ics",
            status: "200 OK",
            body: fresh_body,
            headers: vec![("ETag", "\"9\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/fresh.ics",
            status: "200 OK",
            body: fresh_body,
            headers: vec![("ETag", "\"9\"")],
        },
        Exchange {
            method: "DELETE",
            path: "/cal/fresh.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_create(
        &mut lock(&store),
        cal,
        "/cal/fresh.ics",
        &event("fresh@tca"),
    )
    .unwrap();

    let at = now();
    let first = Sync::new().push_pending(&store, &creds, at).unwrap();
    assert_eq!((first.pushed, first.deferred), (0, 1));
    assert!(
        lock(&store).pending_changes().unwrap()[0].attempts > 0,
        "the claim was persisted before the PUT went out"
    );

    let delete = pending::queue_delete(&mut lock(&store), &target(cal, "/cal/fresh.ics"), false)
        .unwrap()
        .expect("a claimed create reconciles through the queued delete");
    let _ = delete;

    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let second = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!((second.pushed, second.conflicts), (2, 0));
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_receipt_confirmed_truncate_recovers_via_user_confirmation() {
    // The truncate PUT is answered 303 + receipt 200: landed maybe,
    // proven never. Push 1 stays Attempted; push 2 reads the truncated
    // head and conflicts (no inference); the user's confirmation
    // ("the truncate landed — finish it") is the recovery, and push 3
    // creates the saved tail.
    let truncated_body: &'static str = Box::leak(
        SERIES
            .replace(
                "RRULE:FREQ=WEEKLY;COUNT=6",
                "RRULE:FREQ=WEEKLY;UNTIL=20270119T090000Z",
            )
            .into_boxed_str(),
    );
    let tail_body: &'static str = Box::leak({
        let primary_end = SERIES.find("END:VEVENT\r\n").unwrap() + "END:VEVENT\r\n".len();
        let cal_end = SERIES.rfind("END:VCALENDAR").unwrap();
        format!("{}{}", &SERIES[..primary_end], &SERIES[cal_end..])
            .replace("series@tca", "tail@tca")
            .replace("DTSTART:20270105T090000Z", "DTSTART:20270126T090000Z")
            .replace("DTEND:20270105T093000Z", "DTEND:20270126T093000Z")
            .replace("RRULE:FREQ=WEEKLY;COUNT=6", "RRULE:FREQ=WEEKLY;COUNT=3")
            .replace("EXDATE:20270119T090000Z\r\n", "")
            .into_boxed_str()
    });
    let (base, requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: SERIES,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/series.ics",
            status: "303 See Other",
            body: "",
            headers: vec![("Location", "/receipt")],
        },
        Exchange {
            method: "GET",
            path: "/receipt",
            status: "200 OK",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: truncated_body,
            headers: vec![("ETag", "\"2\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: truncated_body,
            headers: vec![("ETag", "\"2\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/tail.ics",
            status: "201 Created",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/tail.ics",
            status: "200 OK",
            body: tail_body,
            headers: vec![("ETag", "\"3\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    let change = pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    let first_at = now();
    let first = Sync::new().push_pending(&store, &creds, first_at).unwrap();
    assert_eq!((first.pushed, first.conflicts, first.deferred), (0, 0, 1));
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].intent["phase"],
        "attempted"
    );

    let later = first_at
        .checked_add(jiff::SignedDuration::from_secs(31))
        .unwrap();
    let second = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!((second.pushed, second.conflicts), (0, 1));
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].state,
        ChangeState::Conflict(pending::OCCURRENCE_GONE.into())
    );

    pending::resolve_confirm_truncate(&lock(&store), change).unwrap();
    let third = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((third.pushed, third.conflicts), (1, 0));
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let tail = lock(&store)
        .server_copy(cal, "/cal/tail.ics")
        .unwrap()
        .unwrap();
    assert!(!tail.local);
    // The recovered tail is the saved Series partition, verified in both
    // the outgoing PUT body and the stored resource.
    let recovered = EventResource::parse(&tail.raw).unwrap();
    assert_eq!(recovered.uid(), "tail@tca");
    let window = "2027-01-01T00:00:00Z".parse::<Timestamp>().unwrap()
        .."2027-03-01T00:00:00Z".parse::<Timestamp>().unwrap();
    let starts: Vec<_> = recovered
        .occurrences(window, &TimeZone::UTC)
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(
        starts,
        [
            "2027-01-26T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-02T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-09T09:00:00Z".parse::<Timestamp>().unwrap(),
        ]
    );
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the fake served every exchange");
    assert_eq!(seen.len(), 7, "{seen:?}");
    let sent_tail_body = seen[5].split("\r\n\r\n").nth(1).expect("a PUT body");
    let sent_tail = EventResource::parse(sent_tail_body).unwrap();
    assert_eq!(sent_tail.uid(), "tail@tca");
    let sent_starts: Vec<_> = sent_tail
        .occurrences(
            "2027-01-01T00:00:00Z".parse::<Timestamp>().unwrap()
                .."2027-03-01T00:00:00Z".parse::<Timestamp>().unwrap(),
            &TimeZone::UTC,
        )
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(
        sent_starts,
        [
            "2027-01-26T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-02T09:00:00Z".parse::<Timestamp>().unwrap(),
            "2027-02-09T09:00:00Z".parse::<Timestamp>().unwrap(),
        ],
        "the outgoing PUT itself carries the recovered partition"
    );
}

#[test]
fn a_delete_queued_during_the_create_put_reconciles_instead_of_cancelling() {
    // The fake holds the Create PUT's response until the test has
    // queued the Delete: the claim persisted before the PUT went out
    // is what the delete sees, so it queues (and later reconciles)
    // instead of cancelling a row whose PUT is already on the wire.
    use std::{sync::Arc, thread};

    let fresh_body = String::from_utf8(event("fresh@tca")).unwrap();
    let server = Http::serve([
        // PUT /cal/fresh.ics: hold the response until the test has queued
        // its Delete: synchronization by channel, not by a fixed sleep a
        // slow runner can outlast.
        Route::new("PUT", "/cal/fresh.ics", 201, "")
            .header("ETag", "\"9\"")
            .held(),
        // Create read-back, delete recheck fetch, DELETE.
        Route::new("GET", "/cal/fresh.ics", 200, fresh_body.clone()).header("ETag", "\"9\""),
        Route::new("GET", "/cal/fresh.ics", 200, fresh_body.clone()).header("ETag", "\"9\""),
        Route::new("DELETE", "/cal/fresh.ics", 204, "").header("ETag", "\"9\""),
    ]);
    let base = server.url();

    let (_dir, store, creds, cal) = fake_store(&base);
    let store = Arc::new(store);
    pending::queue_create(
        &mut lock(&store),
        cal,
        "/cal/fresh.ics",
        &event("fresh@tca"),
    )
    .unwrap();

    let thread_store = Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let at = now();
    let pusher = thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, at));

    // The PUT is on the wire (its response is being held): the delete
    // must queue behind the claimed Create, never cancel it.
    server
        .arrival_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let delete =
        pending::queue_delete(&mut lock(&store), &target(cal, "/cal/fresh.ics"), false).unwrap();
    assert!(
        delete.is_some(),
        "a claimed create is deleted, not cancelled"
    );
    server.release();

    let first = pusher.join().unwrap().unwrap();
    assert_eq!((first.pushed, first.conflicts), (1, 0), "the create landed");

    let second = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(
        (second.pushed, second.conflicts),
        (1, 0),
        "the delete reconciled clean"
    );
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    // And locally the event is gone: only the fake store's own a.ics shows.
    assert_eq!(summaries(&store).len(), 1);
}

#[test]
fn a_create_baseline_from_the_put_response_survives_later_pulls() {
    // Create lands with ETag 9 (attributable: PUT and read-back agree),
    // the waiting Delete persists 9 as its baseline, its first fetch
    // fails (503), a pull then stores ETag 10 — the next attempt must
    // still compare against 9 and conflict, never adopt 10 silently.
    let fresh_body: &'static str = Box::leak(
        String::from_utf8(event("fresh@tca"))
            .unwrap()
            .into_boxed_str(),
    );
    let (base, _requests, extra, _guard) = scripted(vec![
        Exchange {
            method: "PUT",
            path: "/cal/fresh.ics",
            status: "500 Internal Server Error",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "PUT",
            path: "/cal/fresh.ics",
            status: "201 Created",
            body: "",
            headers: vec![("ETag", "\"9\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/fresh.ics",
            status: "200 OK",
            body: fresh_body,
            headers: vec![("ETag", "\"9\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/fresh.ics",
            status: "500 Internal Server Error",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/fresh.ics",
            status: "200 OK",
            body: fresh_body,
            headers: vec![("ETag", "\"10\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_create(
        &mut lock(&store),
        cal,
        "/cal/fresh.ics",
        &event("fresh@tca"),
    )
    .unwrap();
    let at = now();
    Sync::new().push_pending(&store, &creds, at).unwrap(); // claim + 500
    let delete = pending::queue_delete(&mut lock(&store), &target(cal, "/cal/fresh.ics"), false)
        .unwrap()
        .expect("claimed");
    let _ = delete;

    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let landed = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!(
        (landed.pushed, landed.conflicts, landed.deferred),
        (1, 0, 1)
    );
    let delete_intent = lock(&store)
        .pending_changes()
        .unwrap()
        .into_iter()
        .find(|c| c.kind == "delete")
        .unwrap()
        .intent;
    assert_eq!(
        delete_intent["etag"], "\"9\"",
        "persisted at landing: {delete_intent}"
    );
    assert_eq!(delete_intent["await_create"], false);

    // A pull then stores a newer ETag on the row.
    lock(&store)
        .record_server_copy(cal, "/cal/fresh.ics", Some("\"10\""), fresh_body.as_bytes())
        .unwrap();
    let again_at = later
        .checked_add(jiff::SignedDuration::from_secs(31))
        .unwrap();
    let again = Sync::new().push_pending(&store, &creds, again_at).unwrap();
    assert_eq!((again.pushed, again.conflicts), (0, 1));
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes[0].state,
        ChangeState::Conflict(pending::DELETE_RACES_EDIT.into())
    );
    assert!(
        extra
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "no DELETE was sent against the adopted ETag"
    );
}

#[test]
fn a_lost_create_response_adopted_after_another_edit_conflicts_the_delete() {
    // Create PUT lands but its response is lost; another client edits
    // the Event; the retry adopts by UID at the edited ETag — that ETag
    // is not attributable to our Create, so the waiting Delete must
    // conflict (DELETE_RACES_EDIT) and send no DELETE.
    let fresh_body = String::from_utf8(event("fresh@tca")).unwrap();
    let edited_body = fresh_body.replace("SUMMARY:Synced", "SUMMARY:Edited by someone else");
    let server = Http::serve([
        // PUT #1: read and vanish (response lost, write landed).
        Route::drop_connection("PUT", "/cal/fresh.ics"),
        // PUT #2 (retry): collision. Then adoption GET + delete fetch.
        Route::new("PUT", "/cal/fresh.ics", 412, "").header("ETag", "\"9\""),
        Route::new("GET", "/cal/fresh.ics", 200, edited_body.clone()).header("ETag", "\"9\""),
        Route::new("GET", "/cal/fresh.ics", 200, edited_body.clone()).header("ETag", "\"9\""),
    ]);
    let base = server.url();

    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_create(
        &mut lock(&store),
        cal,
        "/cal/fresh.ics",
        &event("fresh@tca"),
    )
    .unwrap();
    let at = now();
    let first = Sync::new().push_pending(&store, &creds, at).unwrap();
    assert_eq!(
        (first.pushed, first.deferred),
        (0, 1),
        "lost response backs off"
    );

    let delete = pending::queue_delete(&mut lock(&store), &target(cal, "/cal/fresh.ics"), false)
        .unwrap()
        .expect("claimed");
    let _ = delete;

    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let second = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!(
        (second.pushed, second.conflicts),
        (1, 1),
        "adopted create lands, delete conflicts"
    );
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes[0].state,
        ChangeState::Conflict(pending::DELETE_RACES_EDIT.into())
    );
    // Anything past the script (a DELETE) would be recorded as unscripted.
    assert!(server.unscripted().is_err(), "no DELETE sent");
}

#[test]
fn a_confirmed_split_resumes_past_a_one_off_head() {
    // DTSTART Jan 8 + one RDATE Jan 10, split at Jan 10: truncation
    // leaves a one-off head (no rule, no RDATEs left). The read-back
    // after the confirmed PUT fails, so the next push must recognise
    // the one-off head as the completed truncation — not EVENT_GONE.
    let head_only: &'static str = Box::leak(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
         BEGIN:VEVENT\r\nUID:oneoff@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20270108T090000Z\r\nDTEND:20270108T093000Z\r\n\
         SUMMARY:One off\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            .into(),
    );
    let full: &'static str = Box::leak(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
         BEGIN:VEVENT\r\nUID:oneoff@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20270108T090000Z\r\nDTEND:20270108T093000Z\r\n\
         RDATE:20270110T090000Z\r\nSUMMARY:One off\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            .into(),
    );
    let tail_body: &'static str = Box::leak(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
         BEGIN:VEVENT\r\nUID:oneoff-tail@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20270110T090000Z\r\nDTEND:20270110T093000Z\r\n\
         SUMMARY:One off\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            .into(),
    );
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/oneoff.ics",
            status: "200 OK",
            body: full,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/oneoff.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/oneoff.ics",
            status: "500 Internal Server Error",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/oneoff.ics",
            status: "200 OK",
            body: head_only,
            headers: vec![("ETag", "\"2\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/tail.ics",
            status: "201 Created",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/tail.ics",
            status: "200 OK",
            body: tail_body,
            headers: vec![("ETag", "\"3\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/oneoff.ics", Some("\"1\""), full.as_bytes())
        .unwrap();
    pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/oneoff.ics"),
        "20270110T090000",
        "oneoff-tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    let at = now();
    let first = Sync::new().push_pending(&store, &creds, at).unwrap();
    assert_eq!((first.pushed, first.conflicts, first.deferred), (0, 0, 1));
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].intent["phase"],
        "confirmed"
    );

    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let second = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!(
        (second.pushed, second.conflicts),
        (1, 0),
        "the saved tail is created"
    );
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn an_amended_reply_is_not_charged_for_the_attempt_it_replaced() {
    // The Reply GET is held, the user amends ACCEPTED -> TENTATIVE, then
    // the GET fails (500): the old attempt's backoff must not land on
    // the amendment — it stays immediately eligible with a clean count.
    use std::{sync::Arc, thread};

    let server = Http::serve([Route::new("GET", "/cal/a.ics", 500, "").held()]);
    let base = server.url();

    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), INVITATION.as_bytes())
        .unwrap();
    let invite_target = target(cal, "/cal/a.ics");
    pending::queue_reply(
        &lock(&store),
        &invite_target,
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();

    let store = Arc::new(store);
    let thread_store = Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let at = now();
    let pusher = thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, at));

    // Amend while the first attempt's GET is in flight.
    server
        .arrival_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let amended = pending::queue_reply(
        &lock(&store),
        &invite_target,
        "invite@tca",
        "mailto:me@example.com",
        "TENTATIVE",
    )
    .unwrap();
    server.release();

    let first = pusher.join().unwrap().unwrap();
    assert_eq!(
        (first.pushed, first.deferred),
        (0, 1),
        "the old attempt deferred"
    );
    let current = lock(&store)
        .pending_changes()
        .unwrap()
        .into_iter()
        .find(|c| c.id == amended)
        .unwrap();
    assert_eq!(current.intent["partstat"], "TENTATIVE");
    assert_eq!(
        current.attempts, 0,
        "the amendment was not charged for the old attempt"
    );
    assert_eq!(current.next_attempt_at, None, "still immediately eligible");
    assert_eq!(current.state, ChangeState::Pending);
}

#[test]
fn an_unconfirmed_edit_write_does_not_settle_when_the_edit_is_absent() {
    // PUT -> 303, receipt 503, target read-back still shows the old
    // title: nothing proved the edit landed, so the intent stays
    // queued instead of being settled on an unchanged copy.
    let (base, requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/a.ics",
            status: "303 See Other",
            body: "",
            headers: vec![("Location", "/receipt")],
        },
        Exchange {
            method: "GET",
            path: "/receipt",
            status: "503 Service Unavailable",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"1\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 1)
    );
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].state, ChangeState::Pending);
    // The full script was consumed — fetch, PUT, receipt, and the target
    // read-back that proved the edit absent (skipping it would leave
    // the seen count short and mask a misclassified receipt error).
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the fake served every exchange");
    assert_eq!(seen.len(), 4, "{seen:?}");
    assert!(seen[3].starts_with("GET /cal/a.ics"), "{}", seen[3]);
}

#[test]
fn a_create_whose_readback_is_a_foreign_event_conflicts_without_overwriting() {
    // PUT -> 303, receipt 200 (the success path, not a 412 collision):
    // the target read-back is a different UID, so the normal Create
    // read-back check must reject it — the local bytes survive
    // untouched and the intent conflicts instead of settling onto the
    // foreign event.
    let foreign: &'static str = Box::leak(
        String::from_utf8(event("foreign@tca"))
            .unwrap()
            .into_boxed_str(),
    );
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "PUT",
            path: "/cal/fresh.ics",
            status: "303 See Other",
            body: "",
            headers: vec![("Location", "/receipt")],
        },
        Exchange {
            method: "GET",
            path: "/receipt",
            status: "200 OK",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/fresh.ics",
            status: "200 OK",
            body: foreign,
            headers: vec![("ETag", "\"9\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let local = event("fresh@tca");
    pending::queue_create(&mut lock(&store), cal, "/cal/fresh.ics", &local).unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    let row = lock(&store)
        .server_copy(cal, "/cal/fresh.ics")
        .unwrap()
        .unwrap();
    assert!(row.local, "still the local row");
    assert_eq!(
        row.raw, local,
        "local bytes untouched by the foreign read-back"
    );
    // The foreign read-back proved our PUT never landed, so the
    // claim was released with the Conflict: the unsent local Create
    // can now be discarded outright (a claimed Create would refuse,
    // and queuing a Delete at this href would delete the foreign
    // Event instead).
    let change = lock(&store).pending_changes().unwrap()[0].id;
    pending::discard_change(&mut lock(&store), change).unwrap();
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    assert!(
        lock(&store)
            .server_copy(cal, "/cal/fresh.ics")
            .unwrap()
            .is_none(),
        "the local row is gone with its intent"
    );
}

#[test]
fn a_delayed_404_landing_after_a_concurrent_confirm_clears_nothing() {
    // Push A fetches the head; its 404 response is held. Push B (main
    // thread) truncates, confirms, and creates the tail meanwhile.
    // When A's stale 404 finally lands, it must stand down: the
    // Confirmed phase (and B's removal of the change) and the freshly
    // stored truncated head all survive untouched.
    use std::{sync::Arc, thread};

    let truncated_body: String = SERIES.replace(
        "RRULE:FREQ=WEEKLY;COUNT=6",
        "RRULE:FREQ=WEEKLY;UNTIL=20270119T090000Z",
    );
    let tail_body: String = {
        let primary_end = SERIES.find("END:VEVENT\r\n").unwrap() + "END:VEVENT\r\n".len();
        let cal_end = SERIES.rfind("END:VCALENDAR").unwrap();
        format!("{}{}", &SERIES[..primary_end], &SERIES[cal_end..])
            .replace("series@tca", "tail@tca")
            .replace("DTSTART:20270105T090000Z", "DTSTART:20270126T090000Z")
            .replace("DTEND:20270105T093000Z", "DTEND:20270126T093000Z")
            .replace("RRULE:FREQ=WEEKLY;COUNT=6", "RRULE:FREQ=WEEKLY;COUNT=3")
            .replace("EXDATE:20270119T090000Z\r\n", "")
    };
    let server = Http::serve([
        // A's fetch: the 404 is held until B has completed the Split.
        Route::new("GET", "/cal/series.ics", 404, "")
            .header("ETag", "\"1\"")
            .held(),
        Route::new("GET", "/cal/series.ics", 200, SERIES).header("ETag", "\"1\""),
        Route::new("PUT", "/cal/series.ics", 204, "").header("ETag", "\"2\""),
        Route::new("GET", "/cal/series.ics", 200, truncated_body.clone()).header("ETag", "\"2\""),
        Route::new("PUT", "/cal/tail.ics", 201, "").header("ETag", "\"3\""),
        Route::new("GET", "/cal/tail.ics", 200, tail_body.clone()).header("ETag", "\"3\""),
    ]);
    let base = server.url();

    let (_dir, store, creds, cal) = fake_store(&base);
    let store = Arc::new(store);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    let thread_store = Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let at = now();
    let stale = thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, at));

    // A's fetch is in flight (its 404 is being held): B completes the
    // whole Split meanwhile.
    server
        .arrival_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let mine = Sync::new()
        .push_pending(&other_process(&_dir), &creds, now())
        .unwrap();
    assert_eq!(
        (mine.pushed, mine.conflicts),
        (1, 0),
        "B completed the Split"
    );

    // Release A's delayed 404: it must stand down, not clear or hide.
    server.release();
    let stale_report = stale.join().unwrap().unwrap();
    assert_eq!((stale_report.pushed, stale_report.conflicts), (0, 0));
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let head = lock(&store)
        .server_copy(cal, "/cal/series.ics")
        .unwrap()
        .unwrap();
    assert!(
        !head.deleted && !head.local,
        "B's truncated head stands live"
    );
    assert!(String::from_utf8_lossy(&head.raw).contains("UNTIL=20270119T090000Z"));
    let tail = lock(&store)
        .server_copy(cal, "/cal/tail.ics")
        .unwrap()
        .unwrap();
    assert!(!tail.local && !tail.deleted);
}

#[test]
fn a_receipt_delete_settles_only_when_the_target_reads_gone() {
    // DELETE -> 303, receipt 409: uncertain, so the push reads the
    // target back — still present, so the Delete stays queued (no
    // conflict, no removal). A later push reads 404 and settles.
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "DELETE",
            path: "/cal/a.ics",
            status: "303 See Other",
            body: "",
            headers: vec![("Location", "/receipt")],
        },
        Exchange {
            method: "GET",
            path: "/receipt",
            status: "409 Conflict",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "404 Not Found",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_delete(&mut lock(&store), &target(cal, "/cal/a.ics"), false).unwrap();

    let at = now();
    let first = Sync::new().push_pending(&store, &creds, at).unwrap();
    assert_eq!((first.pushed, first.conflicts, first.deferred), (0, 0, 1));
    assert_eq!(
        lock(&store).pending_changes().unwrap().len(),
        1,
        "delete still queued"
    );

    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let second = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!((second.pushed, second.conflicts), (1, 0));
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    assert!(
        lock(&store)
            .server_copy(cal, "/cal/a.ics")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_confirmed_split_does_not_resume_over_a_head_with_later_occurrences() {
    // Truncate confirmed (204) but read-back fails; meanwhile another
    // client adds a Jan 29 occurrence back to the head. The retry must
    // not treat Confirmed as proof the head ends at the cut: it
    // conflicts OCCURRENCE_GONE, keeps the phase, sends no tail.
    let later_head: &'static str = Box::leak(
        SERIES
            .replace(
                "RRULE:FREQ=WEEKLY;COUNT=6",
                "RRULE:FREQ=WEEKLY;UNTIL=20270119T090000Z",
            )
            .replace("SUMMARY:Weekly", "RDATE:20270129T090000Z\r\nSUMMARY:Weekly")
            .into_boxed_str(),
    );
    let (base, _requests, extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: SERIES,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/series.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "500 Internal Server Error",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: later_head,
            headers: vec![("ETag", "\"2\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    pending::queue_split(
        &mut lock(&store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();

    let at = now();
    let first = Sync::new().push_pending(&store, &creds, at).unwrap();
    assert_eq!((first.pushed, first.deferred), (0, 1));
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].intent["phase"],
        "confirmed"
    );

    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let second = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!((second.pushed, second.conflicts), (0, 1));
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes[0].state,
        ChangeState::Conflict(pending::OCCURRENCE_GONE.into())
    );
    assert_eq!(
        changes[0].intent["phase"], "confirmed",
        "phase preserved for the user to resolve"
    );
    assert!(
        extra
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "no tail create over the later occurrence"
    );
}

#[test]
fn an_amend_back_to_the_same_reply_is_not_settled_by_the_old_attempt() {
    // ACCEPTED is sent; mid-flight the user amends to TENTATIVE and
    // back to ACCEPTED (payload identical again, revision moved twice).
    // The old attempt's failure must charge neither backoff nor a
    // Conflict to the newest revision: payload equality does not prove
    // the current revision is the one that was sent.
    use std::{sync::Arc, thread};

    let server = Http::serve([Route::new("GET", "/cal/a.ics", 500, "").held()]);
    let base = server.url();

    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), INVITATION.as_bytes())
        .unwrap();
    let invite_target = target(cal, "/cal/a.ics");
    pending::queue_reply(
        &lock(&store),
        &invite_target,
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();

    let store = Arc::new(store);
    let thread_store = Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let at = now();
    let pusher = thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, at));

    server
        .arrival_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    pending::queue_reply(
        &lock(&store),
        &invite_target,
        "invite@tca",
        "mailto:me@example.com",
        "TENTATIVE",
    )
    .unwrap();
    let amended = pending::queue_reply(
        &lock(&store),
        &invite_target,
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();
    server.release();

    let first = pusher.join().unwrap().unwrap();
    assert_eq!(
        (first.pushed, first.deferred),
        (0, 1),
        "the old attempt deferred"
    );
    let current = lock(&store)
        .pending_changes()
        .unwrap()
        .into_iter()
        .find(|c| c.id == amended)
        .unwrap();
    assert_eq!(current.intent["partstat"], "ACCEPTED");
    assert_eq!(
        current.attempts, 0,
        "payload equality does not resurrect the old charge"
    );
    assert_eq!(current.next_attempt_at, None, "still immediately eligible");
    assert_eq!(current.state, ChangeState::Pending);
}

fn truncated_series_body() -> String {
    SERIES.replace(
        "RRULE:FREQ=WEEKLY;COUNT=6",
        "RRULE:FREQ=WEEKLY;UNTIL=20270119T090000Z",
    )
}

fn tail_series_body() -> String {
    let primary_end = SERIES.find("END:VEVENT\r\n").unwrap() + "END:VEVENT\r\n".len();
    let cal_end = SERIES.rfind("END:VCALENDAR").unwrap();
    format!("{}{}", &SERIES[..primary_end], &SERIES[cal_end..])
        .replace("series@tca", "tail@tca")
        .replace("DTSTART:20270105T090000Z", "DTSTART:20270126T090000Z")
        .replace("DTEND:20270105T093000Z", "DTEND:20270126T093000Z")
        .replace("RRULE:FREQ=WEEKLY;COUNT=6", "RRULE:FREQ=WEEKLY;COUNT=3")
        .replace("EXDATE:20270119T090000Z\r\n", "")
}

fn setup_series_split(store: &Mutex<Store>, cal: CalendarId) {
    lock(store)
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    pending::queue_split(
        &mut lock(store),
        &target(cal, "/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();
}

fn split_phase(store: &Mutex<Store>) -> String {
    lock(store).pending_changes().unwrap()[0].intent["phase"]
        .as_str()
        .unwrap_or("")
        .to_owned()
}

#[test]
fn a_404_while_a_truncate_put_is_outstanding_preserves_the_attempt() {
    // Push A saves Attempted and its truncate PUT is held on the wire.
    // Push B (main thread) starts at that Attempted revision and its
    // GET answers 404: the 404 proves nothing about the PUT still in
    // flight, so B must defer — phase, saved tail, and the live head
    // all survive — never clearing the phase a discard could then use
    // to strand the tail. Releasing A lets it confirm and finish.
    let (base, server) = threaded_fake(vec![
        held_step("GET /cal/series.ics", "200 OK", SERIES, "\"1\""),
        HeldStep {
            expect: "PUT /cal/series.ics",
            status: "204 No Content",
            body: String::new(),
            etag: "\"2\"",
            hold: true,
        },
        held_step("GET /cal/series.ics", "404 Not Found", "", "\"1\""),
        held_step(
            "GET /cal/series.ics",
            "200 OK",
            &truncated_series_body(),
            "\"2\"",
        ),
        held_step("PUT /cal/tail.ics", "201 Created", "", "\"3\""),
        held_step("GET /cal/tail.ics", "200 OK", &tail_series_body(), "\"3\""),
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    setup_series_split(&store, cal);

    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let straddling =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, now()));

    // A's PUT is on the wire (Attempted saved); B reads a 404.
    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let mine = Sync::new()
        .push_pending(&other_process(&_dir), &creds, now())
        .unwrap();
    assert_eq!(
        (mine.pushed, mine.conflicts, mine.deferred),
        (0, 0, 1),
        "B defers behind the outstanding PUT"
    );
    assert_eq!(split_phase(&store), "attempted", "phase preserved");
    let head = lock(&store)
        .server_copy(cal, "/cal/series.ics")
        .unwrap()
        .unwrap();
    assert!(!head.deleted, "the head is not tombstoned by the 404");
    let tail = lock(&store)
        .server_copy(cal, "/cal/tail.ics")
        .unwrap()
        .expect("the saved tail row survives");
    assert!(tail.local && !tail.deleted, "the tail stays protected");

    server.release();
    let first = straddling.join().unwrap().unwrap();
    assert_eq!(
        (first.pushed, first.conflicts),
        (1, 0),
        "A finished the Split"
    );
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_delayed_404_after_a_confirmed_truncate_with_failed_readback_tombstones_nothing() {
    // Push A fetches the head; its 404 response is held. Push B
    // truncates and confirms (direct 204), but its read-back fails
    // (500), so the stored head still carries the pre-truncate ETag —
    // only the revision moved. When A's stale 404 lands, the atomic
    // settlement must stand down on the revision check: B's Confirmed
    // phase, the live head, and the saved tail all survive.
    let (base, server) = threaded_fake(vec![
        HeldStep {
            expect: "GET /cal/series.ics",
            status: "404 Not Found",
            body: String::new(),
            etag: "\"1\"",
            hold: true,
        },
        held_step("GET /cal/series.ics", "200 OK", SERIES, "\"1\""),
        held_step("PUT /cal/series.ics", "204 No Content", "", "\"2\""),
        held_step(
            "GET /cal/series.ics",
            "500 Internal Server Error",
            "",
            "\"2\"",
        ),
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    setup_series_split(&store, cal);

    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let stale =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, now()));

    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let mine = Sync::new()
        .push_pending(&other_process(&_dir), &creds, now())
        .unwrap();
    assert_eq!(
        (mine.pushed, mine.conflicts, mine.deferred),
        (0, 0, 1),
        "the failed read-back defers B at Confirmed"
    );
    assert_eq!(split_phase(&store), "confirmed");

    server.release();
    let stale_report = stale.join().unwrap().unwrap();
    assert_eq!(
        (stale_report.pushed, stale_report.conflicts),
        (0, 0),
        "A stands down instead of settling"
    );
    assert_eq!(split_phase(&store), "confirmed", "phase not cleared");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes[0].state, ChangeState::Pending);
    let head = lock(&store)
        .server_copy(cal, "/cal/series.ics")
        .unwrap()
        .unwrap();
    assert!(!head.deleted, "the newer head is not tombstoned");
    let tail = lock(&store)
        .server_copy(cal, "/cal/tail.ics")
        .unwrap()
        .expect("the saved tail row survives");
    assert!(tail.local && !tail.deleted, "the tail stays protected");
}

#[test]
fn an_overlapping_pushs_conflict_does_not_land_on_a_newer_split_revision() {
    // Push A starts at revision 0; its GET is held. Push B advances
    // the Split (Attempted, then Confirmed at revision 2) and defers
    // on a failed read-back. A's held GET now answers with the
    // truncated head: A's cut is gone, but that Conflict was produced
    // at revision 0 and must not be applied to B's newer revision —
    // no fallback to whatever revision is current when A finishes.
    let (base, server) = threaded_fake(vec![
        HeldStep {
            expect: "GET /cal/series.ics",
            status: "200 OK",
            body: truncated_series_body(),
            etag: "\"2\"",
            hold: true,
        },
        held_step("GET /cal/series.ics", "200 OK", SERIES, "\"1\""),
        held_step("PUT /cal/series.ics", "204 No Content", "", "\"2\""),
        held_step(
            "GET /cal/series.ics",
            "500 Internal Server Error",
            "",
            "\"2\"",
        ),
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    setup_series_split(&store, cal);

    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let stale =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, now()));

    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let mine = Sync::new()
        .push_pending(&other_process(&_dir), &creds, now())
        .unwrap();
    assert_eq!((mine.pushed, mine.conflicts, mine.deferred), (0, 0, 1));

    server.release();
    let stale_report = stale.join().unwrap().unwrap();
    assert_eq!(
        (stale_report.pushed, stale_report.conflicts),
        (0, 0),
        "A's stale Conflict is not counted against the newer revision"
    );
    let current = lock(&store).pending_changes().unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(
        current[0].state,
        ChangeState::Pending,
        "B's revision stays pending at Confirmed, not conflicted by A"
    );
    assert_eq!(current[0].intent["phase"], "confirmed");
    assert_eq!(current[0].attempts, 1, "only B's own deferral was charged");
}

#[test]
fn a_404_after_a_recorded_attempt_settles_the_split_atomically() {
    // A first push's truncate PUT is answered only by a receipt
    // (uncertain): Attempted stands with a recorded attempt. A later
    // push reads 404: no PUT is outstanding for that revision any
    // more, so the settlement clears the phase and tombstones the
    // head in one transaction, and the EVENT_GONE Conflict lands at
    // the cleared revision — discardable like any other.
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: SERIES,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/series.ics",
            status: "303 See Other",
            body: "",
            headers: vec![("Location", "/receipt")],
        },
        Exchange {
            method: "GET",
            path: "/receipt",
            status: "500 Internal Server Error",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "404 Not Found",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    setup_series_split(&store, cal);

    let at = now();
    let first = Sync::new().push_pending(&store, &creds, at).unwrap();
    assert_eq!((first.pushed, first.deferred), (0, 1));
    assert_eq!(split_phase(&store), "attempted");

    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let second = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!((second.pushed, second.conflicts), (0, 1));
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes[0].state,
        ChangeState::Conflict(pending::EVENT_GONE.into())
    );
    assert_eq!(
        changes[0].intent["phase"], "none",
        "the phase cleared with it"
    );
    let head = lock(&store)
        .server_copy(cal, "/cal/series.ics")
        .unwrap()
        .unwrap();
    assert!(head.deleted, "the gone head is tombstoned");
}

#[test]
fn a_confirmed_split_whose_head_is_gone_finishes_from_the_saved_tail() {
    // The truncate confirmed (direct 204) but its read-back failed;
    // by the next push the head itself is gone (404). The confirmation
    // stands — the Split finishes by creating the saved tail instead
    // of clearing the phase and stranding its Occurrences.
    let tail_body: &'static str = Box::leak(tail_series_body().into_boxed_str());
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "200 OK",
            body: SERIES,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/series.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "500 Internal Server Error",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/series.ics",
            status: "404 Not Found",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "PUT",
            path: "/cal/tail.ics",
            status: "201 Created",
            body: "",
            headers: vec![("ETag", "\"3\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/tail.ics",
            status: "200 OK",
            body: tail_body,
            headers: vec![("ETag", "\"3\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    setup_series_split(&store, cal);

    let at = now();
    let first = Sync::new().push_pending(&store, &creds, at).unwrap();
    assert_eq!((first.pushed, first.deferred), (0, 1));
    assert_eq!(split_phase(&store), "confirmed");

    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let second = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!((second.pushed, second.conflicts), (1, 0));
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let tail = lock(&store)
        .server_copy(cal, "/cal/tail.ics")
        .unwrap()
        .unwrap();
    assert!(
        !tail.local && !tail.deleted,
        "the tail landed on the server"
    );
    // The missing head's deletion was recorded: tombstoned while the
    // Split stood, then purged once nothing referenced it — either
    // way it stays hidden instead of resurrecting from cached bytes.
    match lock(&store).server_copy(cal, "/cal/series.ics").unwrap() {
        None => {}
        Some(head) => assert!(head.deleted, "the head row is tombstoned"),
    }
}

#[test]
fn a_delete_receipt_reads_back_the_effective_redirected_target() {
    // DELETE /cal/a.ics redirects (301) to /cal/canonical.ics, which
    // answers 303 to a receipt that answers 409: uncertain. The
    // read-back must ask the effective target /cal/canonical.ics —
    // still present there — so the Delete stays queued; a 404 at the
    // original href proves nothing about it. A direct 204 on the
    // next push then settles.
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "DELETE",
            path: "/cal/a.ics",
            status: "301 Moved Permanently",
            body: "",
            headers: vec![("Location", "/cal/canonical.ics")],
        },
        Exchange {
            method: "DELETE",
            path: "/cal/canonical.ics",
            status: "303 See Other",
            body: "",
            headers: vec![("Location", "/receipt")],
        },
        Exchange {
            method: "GET",
            path: "/receipt",
            status: "409 Conflict",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/canonical.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "DELETE",
            path: "/cal/a.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_delete(&mut lock(&store), &target(cal, "/cal/a.ics"), false).unwrap();

    let at = now();
    let first = Sync::new().push_pending(&store, &creds, at).unwrap();
    assert_eq!(
        (first.pushed, first.conflicts, first.deferred),
        (0, 0, 1),
        "still present at the effective target: deferred, not settled"
    );
    assert_eq!(lock(&store).pending_changes().unwrap().len(), 1);

    let later = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
    let second = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!((second.pushed, second.conflicts), (1, 0));
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_delayed_404_with_no_etags_does_not_hide_a_replaced_copy() {
    // The server supplies no ETags. Push A's GET is held; meanwhile a
    // concurrent pull stores a different copy (still no ETag) at the
    // same href. A's delayed 404 must not settle on `None == None`:
    // the bytes moved, so the new copy and the retitle survive.
    let (base, server) = threaded_fake(vec![HeldStep {
        expect: "GET /cal/a.ics",
        status: "404 Not Found",
        body: String::new(),
        etag: "",
        hold: true,
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", None, FAKE_EVENT.as_bytes())
        .unwrap();
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();

    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let stale =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, now()));
    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();

    let replacement = String::from_utf8(event("a@tca"))
        .unwrap()
        .replace("SUMMARY:Synced", "SUMMARY:Theirs");
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", None, replacement.as_bytes())
        .unwrap();

    server.release();
    let report = stale.join().unwrap().unwrap();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 0),
        "the stale 404 stands down"
    );
    let current = lock(&store).pending_changes().unwrap();
    assert_eq!(current.len(), 1, "the retitle is still queued");
    assert_eq!(current[0].state, ChangeState::Pending);
    let row = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert!(!row.deleted, "the replacement copy stays live");
    assert_eq!(row.raw, replacement.as_bytes());
}

#[test]
fn a_current_404_settles_even_when_the_server_supplies_no_etag() {
    // No concurrent replacement: the cached bytes are the ones the
    // fetch started from, so a current 404 settles (Conflict +
    // tombstone) despite both validators being absent.
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "404 Not Found",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", None, FAKE_EVENT.as_bytes())
        .unwrap();
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    let row = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert!(row.deleted, "the gone copy is tombstoned");
}

#[test]
fn a_delayed_404_stands_down_when_the_same_bytes_were_stored_again() {
    // The server supplies no ETags and the resource is recreated with
    // byte-identical content: a concurrent pull stores that copy
    // again before push A's delayed 404 is processed. ETag and bytes
    // both match A's snapshot — only the row's local version moved,
    // and that alone must make the settlement stand down: the live
    // copy and the retitle survive.
    let (base, server) = threaded_fake(vec![HeldStep {
        expect: "GET /cal/a.ics",
        status: "404 Not Found",
        body: String::new(),
        etag: "",
        hold: true,
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", None, FAKE_EVENT.as_bytes())
        .unwrap();
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();

    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let stale =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, now()));
    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();

    // The concurrent pull stores the identical bytes again: ETag
    // (none) and content both unchanged, the row version advanced.
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", None, FAKE_EVENT.as_bytes())
        .unwrap();

    server.release();
    let report = stale.join().unwrap().unwrap();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 0),
        "the stale 404 stands down on the version check alone"
    );
    let current = lock(&store).pending_changes().unwrap();
    assert_eq!(current.len(), 1, "the retitle is still queued");
    assert_eq!(current[0].state, ChangeState::Pending);
    let row = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert!(!row.deleted, "the recreated copy stays live");
}

#[test]
fn a_create_colliding_with_a_foreign_event_releases_its_claim() {
    // PUT answers 412 (AlreadyExists) and the adoption read-back is a
    // foreign UID: the PUT definitively never landed, so the claim
    // is released with the Conflict and the local Create can be
    // discarded — never resolved by deleting the foreign Event.
    let foreign: &'static str = Box::leak(
        String::from_utf8(event("foreign@tca"))
            .unwrap()
            .into_boxed_str(),
    );
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "PUT",
            path: "/cal/fresh.ics",
            status: "412 Precondition Failed",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/fresh.ics",
            status: "200 OK",
            body: foreign,
            headers: vec![("ETag", "\"9\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_create(
        &mut lock(&store),
        cal,
        "/cal/fresh.ics",
        &event("fresh@tca"),
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    let change = lock(&store).pending_changes().unwrap()[0].id;
    pending::discard_change(&mut lock(&store), change).unwrap();
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    assert!(
        lock(&store)
            .server_copy(cal, "/cal/fresh.ics")
            .unwrap()
            .is_none()
    );
}

#[test]
fn discard_refuses_a_change_while_its_push_is_in_flight() {
    // Issue #80: the push's GET is held, so the retitle is picked up
    // but has no outcome yet (attempts still 0). The write may land, so
    // discard refuses until the failed attempt is recorded.
    let (base, server) = threaded_fake(vec![HeldStep {
        expect: "GET /cal/a.ics",
        status: "500 Internal Server Error",
        body: String::new(),
        etag: "",
        hold: true,
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;

    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let push =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, now()));
    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();

    let err = contract::discard_pending_change(&mut lock(&store), change.raw()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::AlreadySynced, "discard mid-push");
    assert!(matches!(
        pending::discard_change(&mut lock(&store), change),
        Err(pending::PendingError::InFlight)
    ));
    assert_eq!(lock(&store).pending_changes().unwrap().len(), 1);

    server.release();
    let report = push.join().unwrap().unwrap();
    assert_eq!((report.pushed, report.deferred), (0, 1));
    assert!(!lock(&store).is_in_flight(change), "the outcome clears it");

    contract::discard_pending_change(&mut lock(&store), change.raw()).unwrap();
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_push_claim_left_behind_by_a_crash_can_be_discarded_after_reopen() {
    // Issue #94: the claim is recorded durably before the request goes
    // out. A crash after the server accepted the write but before the
    // outcome was recorded leaves it behind; the restarted app has no
    // in-memory claim and no recorded attempt. Discard remains an
    // explicit choice if the user decides not to keep the change.
    let (base, _requests, _extra, _guard) = scripted(vec![]);
    let (dir, store, _creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;

    assert!(matches!(
        lock(&store).begin_push(change).unwrap(),
        tca_core::store::PushClaim::Claimed
    ));
    assert!(
        lock(&store).pending_changes().unwrap()[0]
            .push_claimed_at
            .is_some(),
        "the claim is durable before any request goes out"
    );
    drop(store);

    let mut reopened = Store::open(&dir.path().join("tca.db")).unwrap();
    contract::discard_pending_change(&mut reopened, change.raw()).unwrap();
    assert!(reopened.pending_changes().unwrap().is_empty());
}

#[test]
fn a_settled_push_claim_does_not_leak_into_the_next_launch() {
    // Issue #94: once a push settles without a write (its claim
    // released, as on a refused login), the durable claim goes with
    // it — a later reopen must not resurrect a claim.
    let (base, _requests, _extra, _guard) = scripted(vec![]);
    let (dir, store, _creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;

    lock(&store).begin_push(change).unwrap();
    lock(&store).end_push(change).unwrap();
    assert!(
        lock(&store).pending_changes().unwrap()[0]
            .push_claimed_at
            .is_none(),
        "settling clears the durable claim"
    );
    drop(store);

    let reopened = Store::open(&dir.path().join("tca.db")).unwrap();
    let stored = reopened.pending_changes().unwrap()[0].clone();
    assert!(stored.push_claimed_at.is_none());
    assert_eq!(stored.attempts, 0);
    assert_eq!(reopened.pending_changes().unwrap().len(), 1);
}

#[test]
fn a_push_after_reopen_settles_a_claim_left_by_a_crash() {
    // Issue #94, spec test (2) end to end: a claim left by a crashed
    // run leaves its claim until the next push settles the change. The
    // settling push's read fails (500, nothing written): the claim
    // clears and the attempt counts as today.
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "500 Internal Server Error",
        body: "",
        headers: vec![],
    }]);
    let (dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;
    assert!(matches!(
        lock(&store).begin_push(change).unwrap(),
        tca_core::store::PushClaim::Claimed
    ));
    drop(store);

    let reopened = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    Sync::new().push_pending(&reopened, &creds, now()).unwrap();
    let stored = lock(&reopened).pending_changes().unwrap()[0].clone();
    assert!(
        stored.push_claimed_at.is_none(),
        "the settling push clears the claim"
    );
    assert_eq!(stored.attempts, 1);

    contract::discard_pending_change(&mut lock(&reopened), change.raw()).unwrap();
    assert!(lock(&reopened).pending_changes().unwrap().is_empty());
}

#[test]
fn a_refused_login_preserves_a_claim_left_by_a_crash() {
    // The 401 proves this push wrote nothing — not that the crashed
    // push left by the previous run wrote nothing. Its inherited
    // claim survives the settled release until a push records an
    // outcome for the change.
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "401 Unauthorized",
        body: "",
        headers: vec![],
    }]);
    let (dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;
    assert!(matches!(
        lock(&store).begin_push(change).unwrap(),
        tca_core::store::PushClaim::Claimed
    ));
    drop(store);

    let reopened = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    let err = Sync::new()
        .push_pending(&reopened, &creds, now())
        .unwrap_err();
    assert!(matches!(err, SyncError::Unauthorized));
    assert!(!lock(&reopened).is_in_flight(change));
    let stored = lock(&reopened).pending_changes().unwrap()[0].clone();
    assert!(
        stored.push_claimed_at.is_some(),
        "the inherited claim survives"
    );
    assert_eq!(stored.attempts, 0);
    contract::discard_pending_change(&mut lock(&reopened), change.raw()).unwrap();
    assert!(lock(&reopened).pending_changes().unwrap().is_empty());
}

#[test]
fn retry_preserves_a_claim_left_by_a_crash() {
    // Retry sends no request, so it settles nothing: the calendar-gone
    // path can put a claimed change into Conflict without clearing
    // its claim, and retrying that Conflict must preserve the claim
    // before a push records an outcome.
    let (base, _requests, _extra, _guard) = scripted(vec![]);
    let (dir, store, _creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;
    assert!(matches!(
        lock(&store).begin_push(change).unwrap(),
        tca_core::store::PushClaim::Claimed
    ));
    drop(store);

    let mut reopened = Store::open(&dir.path().join("tca.db")).unwrap();
    reopened.mark_calendar_gone(cal).unwrap();
    contract::retry_pending_change(&reopened, change.raw()).unwrap();
    let stored = reopened.pending_changes().unwrap()[0].clone();
    assert_eq!(stored.state, tca_core::store::ChangeState::Pending);
    assert!(
        stored.push_claimed_at.is_some(),
        "retry keeps the outstanding claim"
    );
    assert_eq!(stored.attempts, 0);
}

#[test]
fn a_refused_login_releases_the_claim() {
    // A 401 proves the write never landed: the claim goes, nothing is
    // counted.
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "401 Unauthorized",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;

    let err = Sync::new().push_pending(&store, &creds, now()).unwrap_err();
    assert!(matches!(err, SyncError::Unauthorized));
    assert!(!lock(&store).is_in_flight(change));
    assert_eq!(lock(&store).pending_changes().unwrap().len(), 1);
}

#[test]
fn overlapping_runs_on_one_calendar_take_turns() {
    // Issue #78: run A's GET is held mid-push. Run B on the same
    // Calendar waits for A instead of sending the same change again;
    // once A records its failed attempt, B finds it backing off and
    // leaves it alone. One attempt, one request.
    let (base, server) = threaded_fake(vec![HeldStep {
        expect: "GET /cal/a.ics",
        status: "500 Internal Server Error",
        body: String::new(),
        etag: "",
        hold: true,
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;
    let run = |at: Timestamp| {
        let store = std::sync::Arc::clone(&store);
        let creds = Credentials {
            account: creds.account,
            base_url: creds.base_url.clone(),
            username: creds.username.clone(),
            password: creds.password.clone(),
        };
        std::thread::spawn(move || Sync::new().push_pending(&store, &creds, at))
    };

    let at = now();
    let first = run(at);
    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let second = run(at);
    // B holds a handle on the Calendar's lock (map, A, B and this one)
    // while A holds the lock itself: B is waiting on it, not unscheduled.
    let waiting = std::time::Instant::now();
    while std::sync::Arc::strong_count(&lock(&store).calendar_sync_lock(cal)) < 4 {
        assert!(
            waiting.elapsed() < std::time::Duration::from_secs(10),
            "B never reached the Calendar lock"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!second.is_finished(), "B waits while A holds the Calendar");
    assert!(lock(&store).is_in_flight(change), "A still owns the claim");
    server.release();
    let first = first.join().unwrap().unwrap();
    let second = second.join().unwrap().unwrap();
    assert_eq!((first.pushed, first.deferred), (0, 1));
    assert_eq!((second.pushed, second.deferred), (0, 1), "backing off");
    assert!(!lock(&store).is_in_flight(change));
    let stored = &lock(&store).pending_changes().unwrap()[0];
    assert_eq!(stored.attempts, 1, "B never sent it a second time");
}

#[test]
fn a_change_settled_by_another_push_mid_run_still_blocks_its_resource() {
    // The push holds its first change (on b) on the wire. Meanwhile
    // another push turns the next change (on a) into a Conflict, so this
    // push finds it Gone; the later change on a must not pass it. The
    // fake answers only the one GET: a second request fails the test.
    let (base, server) = threaded_fake(vec![HeldStep {
        expect: "GET /cal/b.ics",
        status: "500 Internal Server Error",
        body: String::new(),
        etag: "",
        hold: true,
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    lock(&store)
        .record_server_copy(cal, "/cal/b.ics", Some("\"1\""), &event("b@tca"))
        .unwrap();
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/b.ics"), "Other").unwrap();
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "First").unwrap();
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Second").unwrap();
    let first_on_a = lock(&store).pending_changes().unwrap()[1].id;

    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let push =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, now()));
    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    lock(&store).mark_conflict(first_on_a, "theirs").unwrap();
    server.release();

    let report = push.join().unwrap().unwrap();
    assert_eq!(report.pushed, 0);
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes[2].attempts, 0,
        "the later change on a was never sent"
    );
}

#[test]
fn dismissing_a_reverted_change_refuses_while_it_is_being_sent() {
    // Another push's revert marks the change Reverted while this push
    // is still sending it: dismissing the notice would drop a write
    // that may yet land.
    let (base, server) = threaded_fake(vec![HeldStep {
        expect: "GET /cal/a.ics",
        status: "500 Internal Server Error",
        body: String::new(),
        etag: "",
        hold: true,
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;

    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let push =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, now()));
    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    lock(&store).mark_reverted(change).unwrap();
    let err = contract::discard_pending_change(&mut lock(&store), change.raw()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::AlreadySynced);

    server.release();
    push.join().unwrap().unwrap();
    contract::discard_pending_change(&mut lock(&store), change.raw()).unwrap();
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_refused_login_on_the_read_back_releases_the_claim_keeps_the_attempt() {
    // The retitle's PUT lands; its read-back answers 401. The write may
    // be live, so the attempt is counted (and persisted across a
    // restart), but the claim is released once the push has ended: a
    // later push can retry instead of deferring forever.
    let body: &'static str = Box::leak(FAKE_EVENT.into());
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/a.ics",
            status: "204 No Content",
            body: "",
            headers: vec![("ETag", "\"2\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "401 Unauthorized",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;

    let err = Sync::new().push_pending(&store, &creds, now()).unwrap_err();
    assert!(matches!(err, SyncError::Unauthorized));
    assert!(lock(&store).accounts().unwrap()[0].needs_login);
    assert!(!lock(&store).is_in_flight(change), "the claim is released");
    assert_eq!(lock(&store).pending_changes().unwrap()[0].attempts, 1);
    assert!(matches!(
        lock(&store).begin_push(change).unwrap(),
        tca_core::store::PushClaim::Claimed
    ));
    lock(&store).end_push(change).unwrap();
}

#[test]
fn a_retryable_read_back_failure_records_backoff() {
    // The retitle's PUT lands; its read-back answers 500, classified
    // RetryLater. The next attempt waits for the recorded backoff.
    let body: &'static str = Box::leak(FAKE_EVENT.into());
    let (base, _requests, _extra, _guard) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal/a.ics",
            status: "204 No Content",
            body: "",
            headers: vec![("ETag", "\"2\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "500 Internal Server Error",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(report.deferred, 1);
    let stored = lock(&store).pending_changes().unwrap()[0].clone();
    assert_eq!(stored.attempts, 1);
    assert!(
        stored.next_attempt_at.is_some(),
        "the retry deadline stands"
    );

    // A Conflict retry clears the attempt bookkeeping.
    lock(&store).mark_pending(change).unwrap();
    assert_eq!(lock(&store).pending_changes().unwrap()[0].attempts, 0);
}

#[test]
fn a_revision_mismatch_still_records_an_unconfirmed_attempt() {
    // The retitle's read-back is held; meanwhile the intent is amended
    // (revision bumped). The 401 records the attempt unconditionally,
    // so the claim can release for a retry while still counting the
    // unconfirmed write against the amended intent.
    let (base, server) = threaded_fake(vec![
        HeldStep {
            expect: "GET /cal/a.ics",
            status: "200 OK",
            body: FAKE_EVENT.to_owned(),
            etag: "\"1\"",
            hold: true,
        },
        held_step("PUT /cal/a.ics", "204 No Content", "", "\"2\""),
        HeldStep {
            expect: "GET /cal/a.ics",
            status: "401 Unauthorized",
            body: String::new(),
            etag: "",
            hold: true,
        },
    ]);
    let (dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), FAKE_EVENT.as_bytes())
        .unwrap();
    let store = std::sync::Arc::new(store);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;
    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let push =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, now()));
    let wait = || {
        server
            .arrival_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    };
    wait(); // The fresh GET is on the wire.
    server.release();
    wait(); // The read-back GET is held, PUT already sent.
    let intent = lock(&store).pending_changes().unwrap()[0].intent.clone();
    lock(&store)
        .set_intent_bumping_revision(change, &intent)
        .unwrap();
    server.release();
    assert!(matches!(push.join().unwrap(), Err(SyncError::Unauthorized)));
    assert!(
        !lock(&store).is_in_flight(change),
        "the claim is released: the attempt was recorded"
    );
    assert_eq!(lock(&store).pending_changes().unwrap()[0].attempts, 1);
    assert!(
        lock(&store).pending_changes().unwrap()[0]
            .next_attempt_at
            .is_none()
    );
    drop(store);
    let reopened = Store::open(&dir.path().join("tca.db")).unwrap();
    let stored = reopened.pending_changes().unwrap()[0].clone();
    assert_eq!(stored.attempts, 1);
    assert!(stored.next_attempt_at.is_none());
}

#[test]
fn an_amended_intent_backs_off_from_its_own_first_attempt() {
    // The Reply's PUT lands; its read-back is held and then answers 500.
    // The user amends the Reply meanwhile, which resets its attempt
    // count. The unconfirmed write is still recorded, but the retry must
    // back off from the amended row's count (its first attempt, 30 s),
    // not from the claimed revision's (issue #226).
    let (base, server) = threaded_fake(vec![
        HeldStep {
            expect: "GET /cal/a.ics",
            status: "200 OK",
            body: INVITATION.to_owned(),
            etag: "\"1\"",
            hold: true,
        },
        held_step("PUT /cal/a.ics", "204 No Content", "", "\"2\""),
        HeldStep {
            expect: "GET /cal/a.ics",
            status: "500 Internal Server Error",
            body: String::new(),
            etag: "",
            hold: true,
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), INVITATION.as_bytes())
        .unwrap();
    let store = std::sync::Arc::new(store);
    let invite = target(cal, "/cal/a.ics");
    let change = pending::queue_reply(
        &lock(&store),
        &invite,
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();
    // Earlier failures: the claimed revision's count would derive a
    // minutes-long backoff, while the amended row starts over at zero.
    for _ in 0..4 {
        lock(&store).note_attempt(change, None).unwrap();
    }
    assert_eq!(lock(&store).pending_changes().unwrap()[0].attempts, 4);

    let thread_store = std::sync::Arc::clone(&store);
    let thread_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let at = now();
    let watch = std::time::Instant::now();
    let push =
        std::thread::spawn(move || Sync::new().push_pending(&thread_store, &thread_creds, at));
    let wait = || {
        server
            .arrival_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    };
    wait(); // The fresh GET is on the wire.
    server.release();
    wait(); // The read-back GET is held, the PUT already sent.
    let amended = pending::queue_reply(
        &lock(&store),
        &invite,
        "invite@tca",
        "mailto:me@example.com",
        "TENTATIVE",
    )
    .unwrap();
    server.release();

    let report = push.join().unwrap().unwrap();
    assert_eq!(report.deferred, 1);
    let took = watch.elapsed().as_secs() as i64;
    let stored = lock(&store)
        .pending_changes()
        .unwrap()
        .into_iter()
        .find(|current| current.id == amended)
        .unwrap();
    assert_eq!(
        stored.attempts, 1,
        "the amendment reset the count, then this one unconfirmed write was charged"
    );
    let wait_s = stored.next_attempt_at.unwrap().as_second() - at.as_second();
    assert!(
        (30..=31 + took).contains(&wait_s),
        "the amended intent backs off from its first attempt, not the claimed revision's: {wait_s} s"
    );
}

#[test]
fn an_overlapping_push_on_the_same_sync_does_not_hide_a_write() {
    // Push A's retitle on the second Calendar lands its PUT; the
    // read-back 401 is held. Push B, on the same Sync, starts a change
    // on the first Calendar meanwhile (its GET held too, so it has
    // begun before A hears back). A must still know its own write went
    // out after A's 401 comes back, with the recorded attempt, even
    // once A's claim is released.
    let (base, server) = threaded_fake(vec![
        held_step("GET /cal2/a.ics", "200 OK", FAKE_EVENT, "\"1\""),
        held_step("PUT /cal2/a.ics", "204 No Content", "", "\"2\""),
        HeldStep {
            expect: "GET /cal2/a.ics",
            status: "401 Unauthorized",
            body: String::new(),
            etag: "",
            hold: true,
        },
        HeldStep {
            expect: "GET /cal/b.ics",
            status: "500 Internal Server Error",
            body: String::new(),
            etag: "",
            hold: true,
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let cal2 = lock(&store)
        .add_calendar(creds.account, "/cal2/", "Second")
        .unwrap();
    lock(&store)
        .record_server_copy(cal2, "/cal2/a.ics", Some("\"1\""), FAKE_EVENT.as_bytes())
        .unwrap();
    lock(&store)
        .record_server_copy(cal, "/cal/b.ics", Some("\"1\""), &event("b@tca"))
        .unwrap();
    let store = std::sync::Arc::new(store);
    pending::queue_retitle(&lock(&store), &target(cal2, "/cal2/a.ics"), "Mine").unwrap();
    let change = lock(&store).pending_changes().unwrap()[0].id;
    let sync = std::sync::Arc::new(Sync::new());
    let run = || {
        let (store, sync) = (std::sync::Arc::clone(&store), std::sync::Arc::clone(&sync));
        let creds = Credentials {
            account: creds.account,
            base_url: creds.base_url.clone(),
            username: creds.username.clone(),
            password: creds.password.clone(),
        };
        std::thread::spawn(move || sync.push_pending(&store, &creds, now()))
    };
    let wait = || {
        server
            .arrival_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    };

    let first = run();
    wait(); // A's read-back is on the wire.
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/b.ics"), "Other").unwrap();
    let second = run();
    wait(); // B has begun its own change.

    server.release();
    assert!(matches!(
        first.join().unwrap(),
        Err(SyncError::Unauthorized)
    ));
    assert!(
        !lock(&store).is_in_flight(change),
        "A's claim is released once its push ended"
    );
    server.release();
    let _ = second.join().unwrap();
}

#[test]
fn a_new_change_is_eligible_for_immediate_push() {
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "500 Internal Server Error",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let report = Sync::new()
        .push_pending(&store, &creds, Timestamp::now())
        .unwrap();
    assert_eq!((report.pushed, report.deferred), (0, 1));
    assert_eq!(lock(&store).pending_changes().unwrap()[0].attempts, 1);
}

#[test]
fn an_unsuccessful_first_push_backs_off_as_before() {
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "500 Internal Server Error",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let pushed_at = Timestamp::now();

    let report = Sync::new().push_pending(&store, &creds, pushed_at).unwrap();
    assert_eq!(
        (report.pushed, report.deferred),
        (0, 1),
        "sent, then backing off"
    );
    let stored = lock(&store).pending_changes().unwrap()[0].clone();
    assert_eq!(stored.attempts, 1, "the server was asked once");
    // The backoff is stored to the second, as it always was, and counted
    // from the attempt, which the push's own run time can carry past
    // the next second.
    let backoff = stored.next_attempt_at.unwrap().as_second() - pushed_at.as_second();
    assert!(
        (30..=31).contains(&backoff),
        "the usual first backoff, counted from the attempt: {backoff} s"
    );
}

#[test]
fn a_reopened_pending_change_is_eligible_for_immediate_push() {
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "500 Internal Server Error",
        body: "",
        headers: vec![],
    }]);
    let (dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let old = Timestamp::from_second(0).unwrap();
    drop(store);

    let reopened = other_process(&dir);
    let report = Sync::new().push_pending(&reopened, &creds, old).unwrap();
    assert_eq!((report.pushed, report.deferred), (0, 1));
    assert_eq!(lock(&reopened).pending_changes().unwrap()[0].attempts, 1);
}

#[test]
fn a_store_reopened_with_a_pending_change_pushes_it_immediately() {
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "500 Internal Server Error",
        body: "",
        headers: vec![],
    }]);
    let (dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    drop(store);

    let reopened = other_process(&dir);
    Sync::new()
        .push_pending(&reopened, &creds, Timestamp::now())
        .unwrap();
    assert_eq!(
        lock(&reopened).pending_changes().unwrap()[0].attempts,
        1,
        "the server was asked"
    );
}

#[test]
fn amending_a_pending_change_keeps_its_identity() {
    let (base, _requests, _extra, _guard) = scripted(vec![]);
    let (_dir, store, _creds, cal) = fake_store(&base);
    let invite = target(cal, "/cal/a.ics");
    let first = lock(&store)
        .queue_change_amending(
            &invite,
            "reply",
            &serde_json::json!({"v": 1, "partstat": "ACCEPTED"}),
        )
        .unwrap();
    let amended = lock(&store)
        .queue_change_amending(
            &invite,
            "reply",
            &serde_json::json!({"v": 1, "partstat": "DECLINED"}),
        )
        .unwrap();
    assert_eq!(amended, first, "the amend replaced the change in place");
}

#[test]
fn changes_are_not_held_while_other_events_retry() {
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/b.ics",
        status: "500 Internal Server Error",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/b.ics", Some("\"1\""), &event("b@tca"))
        .unwrap();
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/b.ics"), "Old enough").unwrap();
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "New").unwrap();

    let report = Sync::new()
        .push_pending(&store, &creds, Timestamp::now())
        .unwrap();
    assert_eq!(report.deferred, 2, "both attempts failed and are deferred");
    let attempts: Vec<u32> = lock(&store)
        .pending_changes()
        .unwrap()
        .iter()
        .map(|change| change.attempts)
        .collect();
    assert_eq!(attempts, vec![1, 1], "both Pending changes were attempted");
}

#[test]
fn a_change_queued_while_an_earlier_calendar_syncs_is_not_delayed() {
    let (base, server) = threaded_fake(vec![HeldStep {
        expect: "GET /cal/a.ics",
        status: "500 Internal Server Error",
        body: String::new(),
        etag: "",
        hold: true,
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let store = std::sync::Arc::new(store);
    let second = lock(&store)
        .add_calendar(creds.account, "/cal2/", "Second")
        .unwrap();
    lock(&store)
        .record_server_copy(second, "/cal2/b.ics", Some("\"1\""), &event("b@tca"))
        .unwrap();
    // Already tried once, so the first Calendar's change is due now.
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Due").unwrap();
    let due = lock(&store).pending_changes().unwrap()[0].id;
    lock(&store).note_attempt(due, None).unwrap();

    let run_store = std::sync::Arc::clone(&store);
    let run_creds = Credentials {
        account: creds.account,
        base_url: creds.base_url.clone(),
        username: creds.username.clone(),
        password: creds.password.clone(),
    };
    let started = Timestamp::now();
    let run = std::thread::spawn(move || Sync::new().push_pending(&run_store, &run_creds, started));
    server
        .arrival_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    // Made while the first Calendar's push is on the wire.
    pending::queue_retitle(&lock(&store), &target(second, "/cal2/b.ics"), "New").unwrap();
    server.release();

    let report = run.join().unwrap().unwrap();
    assert_eq!(report.deferred, 2, "both failed attempts are deferred");
    let fresh = lock(&store)
        .pending_changes()
        .unwrap()
        .into_iter()
        .find(|change| change.target.calendar == second)
        .unwrap();
    assert_eq!(fresh.attempts, 1, "b was attempted by the same run");
}

#[test]
fn a_pending_change_is_not_delayed_by_a_future_queue_timestamp() {
    let (base, _requests, _extra, _guard) = scripted(vec![Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "500 Internal Server Error",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, cal) = fake_store(&base);
    pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    let old = Timestamp::from_second(0).unwrap();
    Sync::new().push_pending(&store, &creds, old).unwrap();
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].attempts,
        1,
        "the server was asked"
    );
}

#[test]
fn a_this_one_edit_pushes_an_override_to_the_server() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "override");
    let href = seeded(&store, id, &scratch.href, "series.ics", SERIES.as_bytes());
    let target = target(scratch.cal, &href);
    pending::queue_override(
        &lock(&store),
        &target,
        "20270126T090000",
        Changes {
            summary: Some("Only this".into()),
            ..Changes::default()
        },
    )
    .unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    assert!(
        on_server.contains("RECURRENCE-ID:20270126T090000Z"),
        "{on_server}"
    );
    assert!(on_server.contains("SUMMARY:Only this"), "{on_server}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_this_one_delete_pushes_an_exdate_and_drops_the_override() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "exclude");
    let href = seeded(&store, id, &scratch.href, "series.ics", SERIES.as_bytes());
    let target = target(scratch.cal, &href);
    pending::queue_exclude(&lock(&store), &target, "20270112T090000").unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    assert!(!on_server.contains("RECURRENCE-ID:20270112"), "{on_server}");
    assert!(
        on_server.contains("EXDATE:20270112T090000Z") || on_server.contains(",20270112T090000Z"),
        "{on_server}"
    );
}

#[test]
fn a_this_and_following_delete_pushes_a_truncated_series() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "replay", "truncate");
    let href = seeded(&store, id, &scratch.href, "series.ics", SERIES.as_bytes());
    let target = target(scratch.cal, &href);
    pending::queue_truncate(&lock(&store), &target, "20270126T090000").unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let on_server = rig_get(&format!("{}{href}", rig_url())).unwrap();
    let parsed = EventResource::parse(on_server.as_bytes()).unwrap();
    let shown: Vec<String> = parsed
        .occurrences(
            "2027-01-01T00:00:00Z".parse().unwrap().."2027-02-15T00:00:00Z".parse().unwrap(),
            &TimeZone::UTC,
        )
        .iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start.to_string(),
            When::AllDay { .. } => "all-day".into(),
        })
        .collect();
    assert_eq!(shown.len(), 2, "{shown:?} in {on_server}");
}

#[test]
fn a_move_pushes_a_create_in_the_target_and_a_delete_in_the_source() {
    let (_dir, store) = rig();
    let id = account(&store);
    let source = scratch(&store, id, "replay", "move-source");
    let target_cal = scratch(&store, id, "replay", "move-target");
    let href = seeded(&store, id, &source.href, "a.ics", &event("a@tca"));
    let target = target(source.cal, &href);
    let moved = String::from_utf8_lossy(&event("a@tca")).replace("SUMMARY:Synced", "SUMMARY:Moved");
    let target_href = format!("{}a.ics", target_cal.href);
    pending::queue_move(
        &mut lock(&store),
        &target,
        target_cal.cal,
        &target_href,
        moved.as_bytes(),
        moved.as_bytes(),
        Some(Changes {
            summary: Some("Moved".into()),
            ..Changes::default()
        }),
    )
    .unwrap();
    // Locally the Event already lives in the target Calendar only.
    assert!(
        lock(&store)
            .local_event(source.cal, "a@tca")
            .unwrap()
            .is_none()
    );
    assert!(
        lock(&store)
            .local_event(target_cal.cal, "a@tca")
            .unwrap()
            .is_some()
    );

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(rig_get(&format!("{}{href}", rig_url())).is_none());
    let on_server = rig_get(&format!("{}{target_href}", rig_url())).unwrap();
    assert!(on_server.contains("SUMMARY:Moved"), "{on_server}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_move_destination_delete_never_trusts_a_read_back_etag_as_its_baseline() {
    // The Move creates the destination: its PUT answers ETag 9, but the
    // read-back already carries another writer's 10. A Delete queued on
    // that destination must not adopt 10 as the baseline it verifies
    // against (and so delete the other writer's edit): it conflicts.
    let (base, requests, extra, _server) = scripted(vec![
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "PUT",
            path: "/cal2/moved.ics",
            status: "201 Created",
            body: "",
            headers: vec![("ETag", "\"9\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal2/moved.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"10\"")],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"1\"")],
        },
        Exchange {
            method: "DELETE",
            path: "/cal/a.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal2/moved.ics",
            status: "200 OK",
            body: FAKE_EVENT,
            headers: vec![("ETag", "\"10\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    let target_cal = lock(&store)
        .add_calendar(creds.account, "/cal2/", "Other")
        .unwrap();
    pending::queue_move(
        &mut lock(&store),
        &target(cal, "/cal/a.ics"),
        target_cal,
        "/cal2/moved.ics",
        FAKE_EVENT.as_bytes(),
        FAKE_EVENT.as_bytes(),
        None,
    )
    .unwrap();
    pending::queue_delete(
        &mut lock(&store),
        &target(target_cal, "/cal2/moved.ics"),
        false,
    )
    .unwrap()
    .expect("queued behind the Move");

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 1), "{report:?}");
    let delete = lock(&store)
        .pending_changes()
        .unwrap()
        .into_iter()
        .find(|change| change.kind == "delete")
        .unwrap();
    assert!(
        matches!(delete.state, ChangeState::Conflict(_)),
        "{:?}",
        delete.state
    );
    let seen = requests.recv().unwrap();
    assert!(
        !seen.iter().any(|line| line.starts_with("DELETE /cal2/")),
        "the other writer's edit was deleted: {seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_to_a_disabled_destination_is_held_until_re_enabled() {
    let (_dir, store) = rig();
    let id = account(&store);
    let source = scratch(&store, id, "replay", "move-source-disabled");
    let target_cal = scratch(&store, id, "replay", "move-target-disabled");
    let href = seeded(&store, id, &source.href, "a.ics", &event("a@tca"));
    let target = target(source.cal, &href);
    let moved = String::from_utf8_lossy(&event("a@tca")).replace("SUMMARY:Synced", "SUMMARY:Moved");
    let target_href = format!("{}a.ics", target_cal.href);
    pending::queue_move(
        &mut lock(&store),
        &target,
        target_cal.cal,
        &target_href,
        moved.as_bytes(),
        moved.as_bytes(),
        Some(Changes {
            summary: Some("Moved".into()),
            ..Changes::default()
        }),
    )
    .unwrap();
    lock(&store)
        .set_calendar_disabled(target_cal.cal, true)
        .unwrap();

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!(
        (report.pushed, report.conflicts),
        (0, 0),
        "a dormant destination holds the move: {report:?}"
    );
    assert_eq!(lock(&store).pending_changes().unwrap().len(), 1);
    assert!(rig_get(&format!("{}{target_href}", rig_url())).is_none());

    lock(&store)
        .set_calendar_disabled(target_cal.cal, false)
        .unwrap();
    // Past the held move's backoff, so the retry is due.
    let later = now()
        .checked_add(jiff::SignedDuration::from_secs(3600))
        .unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), later).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_delete_queued_on_a_moves_destination_settles_after_the_move_creates_it() {
    let (_dir, store) = rig();
    let id = account(&store);
    let source = scratch(&store, id, "replay", "move-delete-source");
    let target_cal = scratch(&store, id, "replay", "move-delete-target");
    let href = seeded(&store, id, &source.href, "a.ics", &event("a@tca"));
    let source_target = target(source.cal, &href);
    let target_href = format!("{}a.ics", target_cal.href);
    pending::queue_move(
        &mut lock(&store),
        &source_target,
        target_cal.cal,
        &target_href,
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();
    // Delete the moved Event before anything has synced.
    pending::queue_delete(
        &mut lock(&store),
        &target(target_cal.cal, &target_href),
        false,
    )
    .unwrap();

    // Two pushes cover either Calendar order: the destination Delete
    // either waits for the Move's create or settles against the
    // validator the create recorded — but it must settle, not conflict.
    let _ = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!(report.conflicts, 0, "{report:?}");
    assert!(rig_get(&format!("{}{href}", rig_url())).is_none());
    assert!(rig_get(&format!("{}{target_href}", rig_url())).is_none());
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

/// Until the Move lands, the server has nothing at the new place: asking for
/// it would read as the Event being gone.
#[test]
fn an_edit_of_a_moved_event_asks_the_server_nothing_until_the_move_landed() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let server = Http::serve_with({
        let requests = Arc::clone(&requests);
        move |exchange| {
            requests
                .lock()
                .unwrap()
                .push(exchange.request().line().to_owned());
            Some(Reply::new(503, ""))
        }
    });
    let (_dir, store, creds, _source, destination, _change) = move_store(&server.url());
    let push = || {
        let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
        assert_eq!((report.pushed, report.conflicts), (0, 0), "{report:?}");
        std::mem::take(&mut *requests.lock().unwrap())
    };
    assert!(!push().is_empty(), "the Move was tried");

    // The Move is backing off when the user edits the Event at its new place.
    pending::queue_retitle(&lock(&store), &target(destination, "/cal2/a.ics"), "Daily").unwrap();
    assert_eq!(push(), Vec::<String>::new());
    let waiting = lock(&store).pending_changes().unwrap();
    assert_eq!(waiting.len(), 2);
    assert!(
        waiting
            .iter()
            .all(|change| change.state == ChangeState::Pending)
    );
}

/// A server takes a UID only once per Calendar: an Event put back while its
/// delete still waits must not be created next to the old copy.
#[test]
fn a_restored_event_waits_until_its_old_copy_is_deleted() {
    let failing = Arc::new(AtomicBool::new(true));
    let writes = Arc::new(Mutex::new(Vec::new()));
    let server = Http::serve_with({
        let (failing, writes) = (Arc::clone(&failing), Arc::clone(&writes));
        move |exchange| {
            let line = exchange.request().line().to_owned();
            if line.starts_with("GET ") {
                return Some(Reply::new(200, FAKE_EVENT).header("ETag", "\"1\""));
            }
            let down = failing.load(Ordering::SeqCst);
            writes
                .lock()
                .unwrap()
                .push(line.trim_end_matches(" HTTP/1.1").to_owned());
            Some(Reply::new(
                match (down, line.starts_with("PUT ")) {
                    (true, _) => 503,
                    (false, true) => 201,
                    (false, false) => 204,
                },
                "",
            ))
        }
    });
    let (_dir, store, creds, cal) = fake_store(&server.url());
    pending::queue_delete(&mut lock(&store), &target(cal, "/cal/a.ics"), false).unwrap();
    pending::queue_create(&mut lock(&store), cal, "/cal/b.ics", &event("a@tca")).unwrap();

    Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(*writes.lock().unwrap(), ["DELETE /cal/a.ics"]);

    failing.store(false, Ordering::SeqCst);
    writes.lock().unwrap().clear();
    let later = now() + jiff::SignedDuration::from_hours(1);
    let report = Sync::new().push_pending(&store, &creds, later).unwrap();
    assert_eq!(report.conflicts, 0, "{report:?}");
    assert_eq!(
        *writes.lock().unwrap(),
        ["DELETE /cal/a.ics", "PUT /cal/b.ics"]
    );
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_move_recreates_a_destination_removed_before_its_delete_retry() {
    let (_dir, store) = rig();
    let id = account(&store);
    let source = scratch(&store, id, "replay", "move-recreate-source");
    let target_cal = scratch(&store, id, "replay", "move-recreate-target");
    let href = seeded(&store, id, &source.href, "a.ics", &event("a@tca"));
    let source_target = target(source.cal, &href);
    let target_href = format!("{}a.ics", target_cal.href);
    let change = pending::queue_move(
        &mut lock(&store),
        &source_target,
        target_cal.cal,
        &target_href,
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();
    // Pretend an earlier push already created the destination and
    // confirmed the phase — then someone else removes it server-side
    // before the delete retry (no sync in between to tell us).
    let dest_url = format!("{}{target_href}", rig_url());
    rig_put(&dest_url, &event("a@tca"));
    let source_etag = lock(&store)
        .server_copy(source.cal, &href)
        .unwrap()
        .and_then(|row| row.etag.clone());
    let confirmed = tca_core::intent::Intent::Move {
        calendar_id: target_cal.cal.raw(),
        href: target_href.clone(),
        uid: "a@tca".into(),
        phase: tca_core::intent::SplitPhase::Confirmed,
        base_etag: source_etag,
        await_create: false,
        changes: None,
        back: None,
    };
    assert!(
        lock(&store)
            .set_intent_checked(change, &confirmed.to_stored().1)
            .unwrap()
    );
    rig_delete(&dest_url);

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    // The destination was recreated and only then the source deleted:
    // at no point was the Event copy-less on the server.
    assert!(
        rig_get(&dest_url).is_some(),
        "destination must be recreated"
    );
    assert!(rig_get(&format!("{}{href}", rig_url())).is_none());
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn chained_moves_settle_in_order_without_losing_the_event() {
    let (_dir, store) = rig();
    let id = account(&store);
    let a = scratch(&store, id, "replay", "chain-a");
    let b = scratch(&store, id, "replay", "chain-b");
    let c = scratch(&store, id, "replay", "chain-c");
    let href = seeded(&store, id, &a.href, "a.ics", &event("a@tca"));
    let a_target = target(a.cal, &href);
    let b_href = format!("{}a.ics", b.href);
    pending::queue_move(
        &mut lock(&store),
        &a_target,
        b.cal,
        &b_href,
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();
    let b_target = target(b.cal, &b_href);
    let c_href = format!("{}a.ics", c.href);
    pending::queue_move(
        &mut lock(&store),
        &b_target,
        c.cal,
        &c_href,
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();

    let _ = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!(report.conflicts, 0, "{report:?}");
    assert!(rig_get(&format!("{}{href}", rig_url())).is_none());
    assert!(rig_get(&format!("{}{b_href}", rig_url())).is_none());
    assert!(rig_get(&format!("{}{c_href}", rig_url())).is_some());
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_move_back_to_its_original_calendar_settles_without_losing_the_event() {
    let (_dir, store) = rig();
    let id = account(&store);
    let a = scratch(&store, id, "replay", "back-a");
    let b = scratch(&store, id, "replay", "back-b");
    let a_href = seeded(&store, id, &a.href, "a.ics", &event("a@tca"));
    let b_href = format!("{}a.ics", b.href);
    pending::queue_move(
        &mut lock(&store),
        &target(a.cal, &a_href),
        b.cal,
        &b_href,
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();
    // Back home before the first move settled: its old href is still held
    // by the tombstone, so the second move lands under a fresh name.
    let back_href = format!("{}a-2.ics", a.href);
    pending::queue_move(
        &mut lock(&store),
        &target(b.cal, &b_href),
        a.cal,
        &back_href,
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();

    let _ = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!(report.conflicts, 0, "{report:?}");
    assert!(rig_get(&format!("{}{a_href}", rig_url())).is_none());
    assert!(rig_get(&format!("{}{b_href}", rig_url())).is_none());
    assert!(rig_get(&format!("{}{back_href}", rig_url())).is_some());
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_move_recreates_a_destination_whose_cached_row_was_purged() {
    let (_dir, store) = rig();
    let id = account(&store);
    let source = scratch(&store, id, "replay", "purge-source");
    let target_cal = scratch(&store, id, "replay", "purge-target");
    let href = seeded(&store, id, &source.href, "a.ics", &event("a@tca"));
    let source_target = target(source.cal, &href);
    let target_href = format!("{}a.ics", target_cal.href);
    let change = pending::queue_move(
        &mut lock(&store),
        &source_target,
        target_cal.cal,
        &target_href,
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();
    let dest_url = format!("{}{target_href}", rig_url());
    rig_put(&dest_url, &event("a@tca"));
    let source_etag = lock(&store)
        .server_copy(source.cal, &href)
        .unwrap()
        .and_then(|row| row.etag.clone());
    let confirmed = tca_core::intent::Intent::Move {
        calendar_id: target_cal.cal.raw(),
        href: target_href.clone(),
        uid: "a@tca".into(),
        phase: tca_core::intent::SplitPhase::Confirmed,
        base_etag: source_etag,
        await_create: false,
        changes: None,
        back: None,
    };
    assert!(
        lock(&store)
            .set_intent_checked(change, &confirmed.to_stored().1)
            .unwrap()
    );
    // Another client removes B; B's sync observes it and purges the
    // cached row, then our delete retry push runs.
    rig_delete(&dest_url);
    lock(&store)
        .remove_resource(target_cal.cal, &target_href)
        .unwrap();

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(
        rig_get(&dest_url).is_some(),
        "destination must be recreated from the live source"
    );
    assert!(rig_get(&format!("{}{href}", rig_url())).is_none());
}

#[test]
fn a_move_attempted_retry_recreates_a_destination_removed_with_a_stale_cached_row() {
    let (_dir, store) = rig();
    let id = account(&store);
    let source = scratch(&store, id, "replay", "attempt-source");
    let target_cal = scratch(&store, id, "replay", "attempt-target");
    let href = seeded(&store, id, &source.href, "a.ics", &event("a@tca"));
    let source_target = target(source.cal, &href);
    let target_href = format!("{}a.ics", target_cal.href);
    let change = pending::queue_move(
        &mut lock(&store),
        &source_target,
        target_cal.cal,
        &target_href,
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();
    // An earlier attempt persisted Attempted and recorded a server
    // copy; meanwhile another client removed the destination.
    let dest_url = format!("{}{target_href}", rig_url());
    rig_put(&dest_url, &event("a@tca"));
    lock(&store)
        .record_server_copy_keeping_delete(
            target_cal.cal,
            &target_href,
            None,
            &event("a@tca"),
            None,
        )
        .unwrap();
    let source_etag = lock(&store)
        .server_copy(source.cal, &href)
        .unwrap()
        .and_then(|row| row.etag.clone());
    let attempted = tca_core::intent::Intent::Move {
        calendar_id: target_cal.cal.raw(),
        href: target_href.clone(),
        uid: "a@tca".into(),
        phase: tca_core::intent::SplitPhase::Attempted,
        base_etag: source_etag,
        await_create: false,
        changes: None,
        back: None,
    };
    assert!(
        lock(&store)
            .set_intent_checked(change, &attempted.to_stored().1)
            .unwrap()
    );
    rig_delete(&dest_url);

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(
        rig_get(&dest_url).is_some(),
        "destination must be recreated, not adopted stale"
    );
    assert!(rig_get(&format!("{}{href}", rig_url())).is_none());
}

#[test]
fn a_move_with_a_missing_destination_releases_its_claim_when_a_date_edit_no_longer_applies() {
    let (_dir, store) = rig();
    let id = account(&store);
    let source = scratch(&store, id, "replay", "kind-source");
    let target_cal = scratch(&store, id, "replay", "kind-target");
    let raw = String::from_utf8(event("a@tca"))
        .unwrap()
        .replace("DTSTART:20261214T090000Z", "DTSTART;VALUE=DATE:20261214")
        .replace("DTEND:20261214T091500Z", "DTEND;VALUE=DATE:20261215");
    let href = seeded(&store, id, &source.href, "a.ics", raw.as_bytes());
    let target_href = format!("{}a.ics", target_cal.href);
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    let changes = Changes {
        times: Some((at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"))),
        all_day: true,
        ..Changes::default()
    };
    let change = pending::queue_move(
        &mut lock(&store),
        &target(source.cal, &href),
        target_cal.cal,
        &target_href,
        raw.as_bytes(),
        raw.as_bytes(),
        Some(changes.clone()),
    )
    .unwrap();
    let attempted = tca_core::intent::Intent::Move {
        calendar_id: target_cal.cal.raw(),
        href: target_href.clone(),
        uid: "a@tca".into(),
        phase: tca_core::intent::SplitPhase::Attempted,
        base_etag: None,
        await_create: false,
        changes: Some(changes),
        back: None,
    };
    assert!(
        lock(&store)
            .set_intent_checked(change, &attempted.to_stored().1)
            .unwrap()
    );
    let source_url = format!("{}{href}", rig_url());
    rig_edit(&source_url, |body| {
        body.replace("DTSTART;VALUE=DATE:20261214", "DTSTART:20261214T090000Z")
            .replace("DTEND;VALUE=DATE:20261215", "DTEND:20261214T091500Z")
    });
    let theirs = rig_get(&source_url).unwrap();
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    assert_eq!(rig_get(&source_url).unwrap(), theirs);
    assert!(rig_get(&format!("{}{target_href}", rig_url())).is_none());
    pending::discard_change(&mut lock(&store), change).unwrap();
}

#[test]
fn a_move_with_a_landed_destination_keeps_its_claim_when_a_date_edit_no_longer_applies() {
    let (_dir, store) = rig();
    let id = account(&store);
    let source = scratch(&store, id, "replay", "landed-kind-source");
    let target_cal = scratch(&store, id, "replay", "landed-kind-target");
    let raw = String::from_utf8(event("a@tca"))
        .unwrap()
        .replace("DTSTART:20261214T090000Z", "DTSTART;VALUE=DATE:20261214")
        .replace("DTEND:20261214T091500Z", "DTEND;VALUE=DATE:20261215");
    let href = seeded(&store, id, &source.href, "a.ics", raw.as_bytes());
    let target_href = format!("{}a.ics", target_cal.href);
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    let changes = Changes {
        times: Some((at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"))),
        all_day: true,
        ..Changes::default()
    };
    let change = pending::queue_move(
        &mut lock(&store),
        &target(source.cal, &href),
        target_cal.cal,
        &target_href,
        raw.as_bytes(),
        raw.as_bytes(),
        Some(changes.clone()),
    )
    .unwrap();
    let attempted = tca_core::intent::Intent::Move {
        calendar_id: target_cal.cal.raw(),
        href: target_href.clone(),
        uid: "a@tca".into(),
        phase: tca_core::intent::SplitPhase::Attempted,
        base_etag: None,
        await_create: false,
        changes: Some(changes),
        back: None,
    };
    assert!(
        lock(&store)
            .set_intent_checked(change, &attempted.to_stored().1)
            .unwrap()
    );
    let destination = format!("{}{target_href}", rig_url());
    rig_put(&destination, raw.as_bytes());
    let source_url = format!("{}{href}", rig_url());
    rig_edit(&source_url, |body| {
        body.replace("DTSTART;VALUE=DATE:20261214", "DTSTART:20261214T090000Z")
            .replace("DTEND;VALUE=DATE:20261215", "DTEND:20261214T091500Z")
    });
    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    assert!(pending::discard_change(&mut lock(&store), change).is_err());
    assert!(rig_get(&source_url).is_some());
    assert!(rig_get(&destination).is_some());
}

#[test]
fn a_move_whose_recreate_landed_but_source_vanished_completes_not_releases() {
    let (_dir, store) = rig();
    let id = account(&store);
    let source = scratch(&store, id, "replay", "lost-source");
    let target_cal = scratch(&store, id, "replay", "lost-target");
    let href = seeded(&store, id, &source.href, "a.ics", &event("a@tca"));
    let source_target = target(source.cal, &href);
    let target_href = format!("{}a.ics", target_cal.href);
    let change = pending::queue_move(
        &mut lock(&store),
        &source_target,
        target_cal.cal,
        &target_href,
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();
    // The recreate PUT landed (response lost, nothing recorded), the
    // Move sits in Attempted, and the source has since been removed
    // server-side by someone else.
    let dest_url = format!("{}{target_href}", rig_url());
    rig_put(&dest_url, &event("a@tca"));
    let attempted = tca_core::intent::Intent::Move {
        calendar_id: target_cal.cal.raw(),
        href: target_href.clone(),
        uid: "a@tca".into(),
        phase: tca_core::intent::SplitPhase::Attempted,
        base_etag: None,
        await_create: false,
        changes: None,
        back: None,
    };
    assert!(
        lock(&store)
            .set_intent_checked(change, &attempted.to_stored().1)
            .unwrap()
    );
    rig_delete(&format!("{}{href}", rig_url()));

    let report = Sync::new().push_pending(&store, &creds(id), now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(
        rig_get(&dest_url).is_some(),
        "landed destination must be kept, not orphaned by a discardable release"
    );
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_move_never_overwrites_a_foreign_event_at_its_destination() {
    let foreign = String::from_utf8(event("other@tca")).unwrap();
    let (base, _requests, extra, _guard) = scripted(vec![]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    lock(&store)
        .record_server_copy_keeping_delete(
            target_calendar,
            "/cal2/a.ics",
            Some("\"9\""),
            foreign.as_bytes(),
            None,
        )
        .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::MOVE_TARGET_TAKEN.into())
    );
    let row = lock(&store)
        .server_copy(target_calendar, "/cal2/a.ics")
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&row.raw).contains("UID:other@tca"));
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_without_its_cached_destination_conflicts_instead_of_guessing_bytes() {
    let (base, _requests, extra, _guard) = scripted(vec![]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    lock(&store)
        .remove_resource(target_calendar, "/cal2/a.ics")
        .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::EVENT_GONE.into())
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn an_attempted_move_whose_source_now_holds_another_event_conflicts_and_releases() {
    let foreign = String::from_utf8(event("other@tca")).unwrap();
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal2/a.ics", "404 Not Found", "", None),
        answer("GET", "/cal/a.ics", "200 OK", &foreign, Some("\"2\"")),
    ]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    set_move_phase(
        &store,
        change,
        target_calendar,
        tca_core::intent::SplitPhase::Attempted,
        Some("\"1\""),
    );

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::EDIT_NO_LONGER_APPLIES.into())
    );
    drop(changes);
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::None
    );
    let seen = requests.recv().unwrap();
    assert!(
        seen.iter().all(|line| !line.starts_with("PUT ")),
        "{seen:?}"
    );
    assert!(
        seen.iter().all(|line| !line.starts_with("DELETE ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_whose_source_became_unreadable_conflicts_without_copying() {
    let (base, requests, extra, _guard) = scripted(vec![answer(
        "GET",
        "/cal/a.ics",
        "200 OK",
        "not a calendar",
        Some("\"2\""),
    )]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::UNREADABLE_COPY.into())
    );
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].starts_with("GET /cal/a.ics"), "{seen:?}");
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_whose_destination_rejects_the_create_is_a_conflict_not_a_revert() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "403 Forbidden", "", None),
    ]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::READ_ONLY.into())
    );
    drop(changes);
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::None
    );
    let seen = requests.recv().unwrap();
    assert!(
        seen.iter().all(|line| !line.starts_with("DELETE ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_never_adopts_a_different_event_the_destination_put_landed_on() {
    let foreign = String::from_utf8(event("other@tca")).unwrap();
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "201 Created", "", Some("\"2\"")),
        answer("GET", "/cal2/a.ics", "200 OK", &foreign, Some("\"2\"")),
    ]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::MOVE_TARGET_TAKEN.into())
    );
    drop(changes);
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::None
    );
    let seen = requests.recv().unwrap();
    assert!(
        seen.iter().all(|line| !line.starts_with("DELETE ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_that_collides_with_a_different_destination_copy_conflicts_and_releases() {
    let foreign = String::from_utf8(event("other@tca")).unwrap();
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "412 Precondition Failed", "", None),
        answer("GET", "/cal2/a.ics", "200 OK", &foreign, Some("\"9\"")),
    ]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::EDIT_NO_LONGER_APPLIES.into())
    );
    drop(changes);
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::None
    );
    let seen = requests.recv().unwrap();
    assert!(
        seen.iter().all(|line| !line.starts_with("DELETE ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_does_not_delete_a_source_edited_on_the_server() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "201 Created", "", Some("\"2\"")),
        answer("GET", "/cal2/a.ics", "200 OK", FAKE_EVENT, Some("\"2\"")),
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"9\"")),
    ]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::DELETE_RACES_EDIT.into())
    );
    let seen = requests.recv().unwrap();
    assert!(
        seen.iter().all(|line| !line.starts_with("DELETE ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_whose_source_is_already_gone_on_the_delete_leg_settles_as_pushed() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "201 Created", "", Some("\"2\"")),
        answer("GET", "/cal2/a.ics", "200 OK", FAKE_EVENT, Some("\"2\"")),
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("DELETE", "/cal/a.ics", "404 Not Found", "", None),
    ]);
    let (_dir, store, creds, _source, _target_calendar, _change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let seen = requests.recv().unwrap();
    assert!(seen[4].starts_with("DELETE /cal/a.ics"), "{seen:?}");
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_retries_when_the_destination_recheck_is_unavailable() {
    let (base, requests, extra, _guard) = scripted(vec![answer(
        "GET",
        "/cal2/a.ics",
        "500 Internal Server Error",
        "",
        None,
    )]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    set_move_phase(
        &store,
        change,
        target_calendar,
        tca_core::intent::SplitPhase::Confirmed,
        Some("\"1\""),
    );

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 0), "{report:?}");
    assert_eq!(report.deferred, 1, "{report:?}");
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::Confirmed
    );
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].starts_with("GET /cal2/a.ics"), "{seen:?}");
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_retries_when_the_source_read_is_unavailable_without_claiming_attempted() {
    let (base, requests, extra, _guard) = scripted(vec![answer(
        "GET",
        "/cal/a.ics",
        "500 Internal Server Error",
        "",
        None,
    )]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 0), "{report:?}");
    assert_eq!(report.deferred, 1, "{report:?}");
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::None
    );
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].starts_with("GET /cal/a.ics"), "{seen:?}");
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_retries_when_the_delete_leg_source_read_is_unavailable() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "201 Created", "", Some("\"2\"")),
        answer("GET", "/cal2/a.ics", "200 OK", FAKE_EVENT, Some("\"2\"")),
        answer("GET", "/cal/a.ics", "500 Internal Server Error", "", None),
    ]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 0), "{report:?}");
    assert_eq!(report.deferred, 1, "{report:?}");
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::Confirmed
    );
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 4, "{seen:?}");
    assert!(
        seen.iter().all(|line| !line.starts_with("DELETE ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_confirmed_move_whose_destination_still_exists_only_deletes_the_source() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal2/a.ics", "200 OK", FAKE_EVENT, Some("\"2\"")),
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("DELETE", "/cal/a.ics", "204 No Content", "", None),
    ]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    set_move_phase(
        &store,
        change,
        target_calendar,
        tca_core::intent::SplitPhase::Confirmed,
        Some("\"1\""),
    );

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert!(
        seen.iter().all(|line| !line.starts_with("PUT ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn an_attempted_move_without_a_cached_destination_adopts_a_landed_target_when_source_is_gone() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal2/a.ics", "200 OK", FAKE_EVENT, Some("\"2\"")),
        answer("GET", "/cal/a.ics", "404 Not Found", "", None),
        answer("GET", "/cal2/a.ics", "200 OK", FAKE_EVENT, Some("\"2\"")),
        answer("GET", "/cal/a.ics", "404 Not Found", "", None),
    ]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    lock(&store)
        .remove_resource(target_calendar, "/cal2/a.ics")
        .unwrap();
    set_move_phase(
        &store,
        change,
        target_calendar,
        tca_core::intent::SplitPhase::Attempted,
        Some("\"1\""),
    );

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 4, "{seen:?}");
    assert!(
        seen.iter().all(|line| !line.starts_with("PUT ")),
        "{seen:?}"
    );
    assert!(
        seen.iter().all(|line| !line.starts_with("DELETE ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn an_attempted_move_without_destination_or_source_conflicts_and_releases() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal2/a.ics", "404 Not Found", "", None),
        answer("GET", "/cal/a.ics", "404 Not Found", "", None),
        answer("GET", "/cal2/a.ics", "404 Not Found", "", None),
    ]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    lock(&store)
        .remove_resource(target_calendar, "/cal2/a.ics")
        .unwrap();
    set_move_phase(
        &store,
        change,
        target_calendar,
        tca_core::intent::SplitPhase::Attempted,
        Some("\"1\""),
    );

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::EVENT_GONE.into())
    );
    drop(changes);
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::None
    );
    let seen = requests.recv().unwrap();
    assert!(
        seen.iter().all(|line| !line.starts_with("PUT ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_from_a_local_only_source_only_creates_in_the_target() {
    let fresh = String::from_utf8(event("fresh@tca")).unwrap();
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/new.ics", "404 Not Found", "", None),
        answer("PUT", "/cal2/new.ics", "201 Created", "", Some("\"2\"")),
        answer("GET", "/cal2/new.ics", "200 OK", &fresh, Some("\"2\"")),
    ]);
    let (_dir, store, creds, source) = fake_store(&base);
    pending::queue_create(
        &mut lock(&store),
        source,
        "/cal/new.ics",
        &event("fresh@tca"),
    )
    .unwrap();
    let target_calendar = lock(&store)
        .add_calendar(creds.account, "/cal2/", "Target")
        .unwrap();
    pending::queue_move(
        &mut lock(&store),
        &target(source, "/cal/new.ics"),
        target_calendar,
        "/cal2/new.ics",
        &event("fresh@tca"),
        &event("fresh@tca"),
        None,
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert!(
        seen.iter().all(|line| !line.starts_with("DELETE ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_chained_move_waits_for_the_move_that_creates_its_source() {
    let (base, requests, extra, _guard) = scripted(vec![answer(
        "GET",
        "/cal/a.ics",
        "500 Internal Server Error",
        "",
        None,
    )]);
    let (_dir, store, creds, source) = fake_store(&base);
    let target_calendar = lock(&store)
        .add_calendar(creds.account, "/cal2/", "Target")
        .unwrap();
    pending::queue_move(
        &mut lock(&store),
        &target(source, "/cal/a.ics"),
        source,
        "/cal/b.ics",
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();
    pending::queue_move(
        &mut lock(&store),
        &target(source, "/cal/b.ics"),
        target_calendar,
        "/cal2/b.ics",
        &event("a@tca"),
        &event("a@tca"),
        None,
    )
    .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 0), "{report:?}");
    assert_eq!(report.deferred, 2, "{report:?}");
    assert_eq!(lock(&store).pending_changes().unwrap().len(), 2);
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].starts_with("GET /cal/a.ics"), "{seen:?}");
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_whose_receipt_delete_landed_settles_after_verifying_the_source_is_gone() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "201 Created", "", Some("\"2\"")),
        answer("GET", "/cal2/a.ics", "200 OK", FAKE_EVENT, Some("\"2\"")),
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        Exchange {
            method: "DELETE",
            path: "/cal/a.ics",
            status: "303 See Other",
            body: "",
            headers: vec![("Location", "/cal/receipt")],
        },
        answer("GET", "/cal/receipt", "200 OK", "receipt", None),
        answer("GET", "/cal/a.ics", "404 Not Found", "", None),
    ]);
    let (_dir, store, creds, _source, _target_calendar, _change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 7, "{seen:?}");
    assert!(seen[4].starts_with("DELETE /cal/a.ics"), "{seen:?}");
    assert!(seen[5].starts_with("GET /cal/receipt"), "{seen:?}");
    assert!(seen[6].starts_with("GET /cal/a.ics"), "{seen:?}");
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_to_a_destination_calendar_that_vanished_conflicts_without_a_request() {
    let (base, _requests, extra, _guard) = scripted(vec![]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    lock(&store).mark_calendar_gone(target_calendar).unwrap();
    assert!(lock(&store).remove_gone_calendar(target_calendar).unwrap());

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::EVENT_GONE.into())
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_adopts_an_identical_destination_already_in_the_cache_and_deletes_the_source() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("DELETE", "/cal/a.ics", "204 No Content", "", None),
    ]);
    let (_dir, store, creds, _source, target_calendar, _change) = move_store(&base);
    lock(&store)
        .record_server_copy_keeping_delete(
            target_calendar,
            "/cal2/a.ics",
            Some("\"2\""),
            &event("a@tca"),
            None,
        )
        .unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(
        seen.iter().all(|line| !line.starts_with("PUT ")),
        "{seen:?}"
    );
    assert!(seen[1].starts_with("DELETE /cal/a.ics"), "{seen:?}");
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_retries_when_the_destination_recheck_source_is_gone_and_target_fails() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal2/a.ics", "404 Not Found", "", None),
        answer("GET", "/cal/a.ics", "404 Not Found", "", None),
        answer("GET", "/cal2/a.ics", "500 Internal Server Error", "", None),
    ]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    lock(&store)
        .remove_resource(target_calendar, "/cal2/a.ics")
        .unwrap();
    set_move_phase(
        &store,
        change,
        target_calendar,
        tca_core::intent::SplitPhase::Attempted,
        Some("\"1\""),
    );

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 0), "{report:?}");
    assert_eq!(report.deferred, 1, "{report:?}");
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::Attempted
    );
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert!(
        seen.iter().all(|line| !line.starts_with("PUT ")),
        "{seen:?}"
    );
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_whose_source_meeting_becomes_organized_by_me_conflicts() {
    let meeting = hosted().replace("UID:invite@tca", "UID:a@tca");
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal2/a.ics", "404 Not Found", "", None),
        answer("GET", "/cal/a.ics", "200 OK", &meeting, Some("\"2\"")),
    ]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    lock(&store)
        .set_account_user_addresses(creds.account, &["me@example.com".into()])
        .unwrap();
    set_move_phase(
        &store,
        change,
        target_calendar,
        tca_core::intent::SplitPhase::Attempted,
        Some("\"1\""),
    );

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::MEETING_CANNOT_MOVE.into())
    );
    drop(changes);
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::None
    );
    assert_eq!(requests.recv().unwrap().len(), 2);
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_whose_unreadable_source_was_attempted_releases_its_claim() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal2/a.ics", "404 Not Found", "", None),
        answer(
            "GET",
            "/cal/a.ics",
            "200 OK",
            "not a calendar",
            Some("\"2\""),
        ),
    ]);
    let (_dir, store, creds, _source, target_calendar, change) = move_store(&base);
    set_move_phase(
        &store,
        change,
        target_calendar,
        tca_core::intent::SplitPhase::Attempted,
        Some("\"1\""),
    );

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(
        changes.iter().find(|c| c.id == change).unwrap().state,
        ChangeState::Conflict(pending::UNREADABLE_COPY.into())
    );
    drop(changes);
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::None
    );
    assert_eq!(requests.recv().unwrap().len(), 2);
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_whose_delete_request_fails_keeps_the_confirmed_phase_for_retry() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "201 Created", "", Some("\"2\"")),
        answer("GET", "/cal2/a.ics", "200 OK", FAKE_EVENT, Some("\"2\"")),
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer(
            "DELETE",
            "/cal/a.ics",
            "500 Internal Server Error",
            "",
            None,
        ),
    ]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 0), "{report:?}");
    assert_eq!(report.deferred, 1, "{report:?}");
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::Confirmed
    );
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 5, "{seen:?}");
    assert!(seen[4].starts_with("DELETE /cal/a.ics"), "{seen:?}");
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_move_whose_receipt_delete_left_the_source_keeps_retrying() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "201 Created", "", Some("\"2\"")),
        answer("GET", "/cal2/a.ics", "200 OK", FAKE_EVENT, Some("\"2\"")),
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        Exchange {
            method: "DELETE",
            path: "/cal/a.ics",
            status: "303 See Other",
            body: "",
            headers: vec![("Location", "/cal/receipt")],
        },
        answer("GET", "/cal/receipt", "200 OK", "receipt", None),
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
    ]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (0, 0), "{report:?}");
    assert_eq!(report.deferred, 1, "{report:?}");
    assert_eq!(lock(&store).pending_changes().unwrap().len(), 1);
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::Confirmed
    );
    let seen = requests.recv().unwrap();
    assert_eq!(seen.len(), 7, "{seen:?}");
    assert!(seen[6].starts_with("GET /cal/a.ics"), "{seen:?}");
    assert!(extra.try_recv().is_err(), "unscripted request");
}

#[test]
fn a_reminder_only_edit_reaches_another_organizers_meeting() {
    let served: &'static str = Box::leak(
        INVITATION
            .replace("me@example.com", "ann@example.org")
            .into(),
    );
    let stored: &'static str = Box::leak(
        served
            .replace(
                "END:VEVENT",
                "BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Invitation\r\n\
                 TRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VEVENT",
            )
            .into(),
    );
    let get = |body, etag| Exchange {
        method: "GET",
        path: "/cal/a.ics",
        status: "200 OK",
        body,
        headers: vec![("ETag", etag)],
    };
    let (base, requests, _extra, _guard) = scripted(vec![
        get(served, "\"1\""),
        Exchange {
            method: "PUT",
            path: "/cal/a.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
        get(stored, "\"2\""),
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .set_account_user_addresses(creds.account, &["me@example.com".into()])
        .unwrap();
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), served.as_bytes())
        .unwrap();
    pending::queue_edit(
        &lock(&store),
        &target(cal, "/cal/a.ics"),
        Changes {
            reminders: Some(vec![10]),
            ..Changes::default()
        },
    )
    .unwrap();
    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(seen[1].contains("BEGIN:VALARM"), "{}", seen[1]);
}

/// The head of a Split becomes another organizer's after its truncate was
/// confirmed: the saved tail still lands, but a head that repeats past the
/// cut again is not truncated a second time.
#[test]
fn a_confirmed_split_finishes_beside_a_head_that_changed_hands() {
    let series = |uid: &str, organizer: &str, day: u32, more: &str| -> &'static str {
        Box::leak(
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                 BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
                 DTSTART:202701{day:02}T090000Z\r\nDTEND:202701{day:02}T093000Z\r\n\
                 {more}SUMMARY:One off\r\nORGANIZER:mailto:{organizer}\r\n\
                 ATTENDEE:mailto:guest@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            )
            .into(),
        )
    };
    let rdate = "RDATE:20270110T090000Z\r\n";
    let full = series("a@tca", "me@example.com", 8, rdate);
    let tail = series("tail@tca", "me@example.com", 10, "");
    for (head, lands) in [
        (series("a@tca", "boss@example.org", 8, ""), true),
        (series("a@tca", "boss@example.org", 8, rdate), false),
    ] {
        let step = |method, path, status, body, etag: Option<&'static str>| Exchange {
            method,
            path,
            status,
            body,
            headers: etag.map(|etag| ("ETag", etag)).into_iter().collect(),
        };
        let mut script = vec![
            step("GET", "/cal/a.ics", "200 OK", full, Some("\"1\"")),
            step("PUT", "/cal/a.ics", "204 No Content", "", None),
            step("GET", "/cal/a.ics", "500 Internal Server Error", "", None),
            step("GET", "/cal/a.ics", "200 OK", head, Some("\"2\"")),
        ];
        if lands {
            script.push(step("PUT", "/cal/tail.ics", "201 Created", "", None));
            script.push(step("GET", "/cal/tail.ics", "200 OK", tail, Some("\"3\"")));
        }
        let (base, requests, extra, _guard) = scripted(script);
        let (_dir, store, creds, cal) = fake_store(&base);
        lock(&store)
            .set_account_user_addresses(creds.account, &["me@example.com".into()])
            .unwrap();
        lock(&store)
            .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), full.as_bytes())
            .unwrap();
        pending::queue_split(
            &mut lock(&store),
            &target(cal, "/cal/a.ics"),
            "20270110T090000",
            "tail@tca",
            "/cal/tail.ics",
            None,
        )
        .unwrap();
        let first = Sync::new().push_pending(&store, &creds, now()).unwrap();
        assert_eq!(first.deferred, 1);
        let later = now()
            .checked_add(jiff::SignedDuration::from_secs(31))
            .unwrap();
        let second = Sync::new().push_pending(&store, &creds, later).unwrap();
        assert_eq!(
            (second.pushed, second.conflicts),
            if lands { (1, 0) } else { (0, 1) }
        );
        requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(extra.try_recv().is_err(), "an unscripted request");
    }
}

#[test]
fn a_delete_of_a_meeting_whose_organizer_address_was_withdrawn_is_not_sent() {
    // The copy and its ETag never changed: only the Account's addresses did.
    for addresses in [vec!["mailto:other@example.com".to_owned()], vec![]] {
        let (base, _requests, extra, _guard) = scripted(vec![Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: Box::leak(hosted().into()),
            headers: vec![("ETag", "\"1\"")],
        }]);
        let (_dir, store, creds, cal) = fake_store(&base);
        lock(&store)
            .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), hosted().as_bytes())
            .unwrap();
        pending::queue_delete(&mut lock(&store), &target(cal, "/cal/a.ics"), false).unwrap();
        lock(&store)
            .set_account_user_addresses(creds.account, &addresses)
            .unwrap();
        let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
        assert_eq!((report.pushed, report.conflicts), (0, 1));
        assert!(matches!(
            &lock(&store).pending_changes().unwrap()[0].state,
            ChangeState::Conflict(reason) if reason == pending::READ_ONLY
        ));
        assert!(extra.try_recv().is_err(), "the DELETE went out");
    }
}

/// One scripted answer at `path`.
fn answer(
    method: &'static str,
    path: &'static str,
    status: &'static str,
    body: &str,
    etag: Option<&'static str>,
) -> Exchange {
    Exchange {
        method,
        path,
        status,
        body: Box::leak(body.into()),
        headers: etag.map(|etag| ("ETag", etag)).into_iter().collect(),
    }
}

/// A store holding `copy` at `/cal/a.ics` for a user known as
/// me@example.com, in front of a server that answers `script` in order.
struct Meeting {
    _dir: tempfile::TempDir,
    store: Mutex<Store>,
    creds: Credentials,
    cal: CalendarId,
    requests: std::sync::mpsc::Receiver<Vec<String>>,
    extra: std::sync::mpsc::Receiver<String>,
    _guard: support::Handle,
}

impl Meeting {
    fn new(copy: &str, script: Vec<Exchange>) -> Self {
        let (base, requests, extra, _guard) = scripted(script);
        let (_dir, store, creds, cal) = fake_store(&base);
        lock(&store)
            .set_account_user_addresses(creds.account, &["me@example.com".into()])
            .unwrap();
        lock(&store)
            .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), copy.as_bytes())
            .unwrap();
        Self {
            _dir,
            store,
            creds,
            cal,
            requests,
            extra,
            _guard,
        }
    }

    fn target(&self) -> Target {
        target(self.cal, "/cal/a.ics")
    }

    /// Nothing waits any more, and the Event is gone from the Calendar.
    fn assert_deleted(&self) {
        assert!(lock(&self.store).pending_changes().unwrap().is_empty());
        assert!(summaries(&self.store).is_empty());
    }

    fn push(&self) -> tca_core::sync::PushReport {
        Sync::new()
            .push_pending(&self.store, &self.creds, now())
            .unwrap()
    }

    /// The scripted requests, once all arrived and nothing beyond them did.
    fn requests(&self) -> Vec<String> {
        let seen = self
            .requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(self.extra.try_recv().is_err(), "an unscripted request");
        seen
    }

    fn only_state(&self) -> ChangeState {
        let changes = lock(&self.store).pending_changes().unwrap();
        assert_eq!(changes.len(), 1);
        changes[0].state.clone()
    }
}

fn guest(address: &str) -> tca_core::ical::AttendeeChange {
    tca_core::ical::AttendeeChange::Add {
        address: address.into(),
        name: None,
        role: tca_core::ical::AttendeeRole::Required,
    }
}

#[test]
fn an_organizers_attendee_change_stores_what_the_scheduling_server_made_of_it() {
    // The server rewrites the body, reports a delivery failure and gives
    // the PUT no ETag.
    let rewritten = hosted().replace(
        "END:VEVENT",
        "ATTENDEE;PARTSTAT=NEEDS-ACTION;SCHEDULE-STATUS=5.1:mailto:new@example.org\r\nEND:VEVENT",
    );
    let meeting = Meeting::new(
        &hosted(),
        vec![
            answer("GET", "/cal/a.ics", "200 OK", &hosted(), Some("\"1\"")),
            answer("PUT", "/cal/a.ics", "204 No Content", "", None),
            answer("GET", "/cal/a.ics", "200 OK", &rewritten, Some("\"2\"")),
        ],
    );
    pending::queue_edit(
        &lock(&meeting.store),
        &meeting.target(),
        Changes {
            attendees: vec![guest("new@example.org")],
            ..Changes::default()
        },
    )
    .unwrap();
    let report = meeting.push();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    let put = meeting.requests()[1].replace("\r\n ", "");
    assert!(put.contains("mailto:new@example.org"), "{put}");
    assert!(put.contains("SEQUENCE:1"), "{put}");

    let detail = contract::get_occurrence(
        &lock(&meeting.store),
        &contract::OccurrenceId {
            calendar_id: meeting.cal.raw(),
            uid: "invite@tca".into(),
            recurrence_id: None,
        },
        "UTC",
    )
    .unwrap();
    let delivery: Vec<_> = detail.attendees.iter().map(|one| one.delivery).collect();
    assert_eq!(
        delivery,
        [None, Some(tca_core::attendees::DeliveryState::Failed)]
    );
}

/// What the server holds by the time an attendee change is sent decides
/// whether it may still go out.
#[test]
fn an_attendee_change_never_reaches_another_event_or_organizer() {
    let replaced = hosted().replace("UID:invite@tca", "UID:other@tca");
    // Nobody is invited there yet, so it isn't a meeting of theirs.
    let theirs: String = INVITATION
        .split_inclusive("\r\n")
        .filter(|line| !line.starts_with("ATTENDEE"))
        .collect();
    let replaced_by_theirs = INVITATION.replace("UID:invite@tca", "UID:other@tca");
    for (served, reason) in [
        (replaced, pending::EVENT_GONE),
        (replaced_by_theirs, pending::EVENT_GONE),
        (theirs, pending::READ_ONLY),
    ] {
        let meeting = Meeting::new(
            &hosted(),
            vec![answer(
                "GET",
                "/cal/a.ics",
                "200 OK",
                &served,
                Some("\"2\""),
            )],
        );
        pending::queue_edit(
            &lock(&meeting.store),
            &meeting.target(),
            Changes {
                attendees: vec![guest("new@example.org")],
                ..Changes::default()
            },
        )
        .unwrap();
        assert_eq!(meeting.push().conflicts, 1, "{reason}");
        meeting.requests();
        assert_eq!(meeting.only_state(), ChangeState::Conflict(reason.into()));
    }
}

#[test]
fn a_split_that_invites_never_truncates_another_event_or_organizer() {
    let series = hosted().replace("SUMMARY:", "RRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:");
    let replaced = series.replace("UID:invite@tca", "UID:other@tca");
    let theirs: String = series
        .replace(
            "ORGANIZER:mailto:me@example.com",
            "ORGANIZER:mailto:boss@example.org",
        )
        .split_inclusive("\r\n")
        .filter(|line| !line.starts_with("ATTENDEE"))
        .collect();
    for (served, reason) in [
        (replaced, pending::EVENT_GONE),
        (theirs, pending::READ_ONLY),
    ] {
        let meeting = Meeting::new(
            &series,
            vec![answer(
                "GET",
                "/cal/a.ics",
                "200 OK",
                &served,
                Some("\"2\""),
            )],
        );
        pending::queue_split(
            &mut lock(&meeting.store),
            &meeting.target(),
            "20261216T090000Z",
            "tail@tca",
            "/cal/tail.ics",
            Some(Changes {
                attendees: vec![guest("new@example.org")],
                ..Changes::default()
            }),
        )
        .unwrap();
        assert_eq!(meeting.push().conflicts, 1, "{reason}");
        meeting.requests();
        assert_eq!(meeting.only_state(), ChangeState::Conflict(reason.into()));
    }
}

#[test]
fn an_invitation_names_its_organizer_even_if_the_server_lost_it() {
    let bare: String = hosted()
        .split_inclusive("\r\n")
        .filter(|line| !line.starts_with("ATTENDEE") && !line.starts_with("ORGANIZER"))
        .collect();
    let meeting = Meeting::new(
        &hosted(),
        vec![
            answer("GET", "/cal/a.ics", "200 OK", &bare, Some("\"2\"")),
            answer("PUT", "/cal/a.ics", "204 No Content", "", Some("\"3\"")),
            answer("GET", "/cal/a.ics", "200 OK", &hosted(), Some("\"3\"")),
        ],
    );
    lock(&meeting.store)
        .set_account_scheduling(meeting.creds.account, true)
        .unwrap();
    let known = tca_core::attendees::AttendeeInput {
        address: "guest@example.org".into(),
        name: None,
        role: tca_core::ical::AttendeeRole::Required,
    };
    let new = tca_core::attendees::AttendeeInput {
        address: "new@example.org".into(),
        ..known.clone()
    };
    contract::update_event(
        &mut lock(&meeting.store),
        &contract::OccurrenceId {
            calendar_id: meeting.cal.raw(),
            uid: "invite@tca".into(),
            recurrence_id: None,
        },
        &contract::EventFields {
            attendees: Some(tca_core::attendees::AttendeesEdit {
                before: vec![known.clone()],
                after: vec![known, new],
            }),
            ..contract::EventFields::default()
        },
        contract::Scope::All,
        "UTC",
    )
    .unwrap();
    assert_eq!(meeting.push().conflicts, 0);
    let put = meeting.requests()[1].replace("\r\n ", "");
    assert!(put.contains("mailto:new@example.org"), "{put}");
    assert!(put.contains("ORGANIZER:mailto:me@example.com"), "{put}");
}

#[test]
fn a_split_that_invites_names_its_organizer_even_if_the_server_lost_it() {
    let series = hosted().replace("SUMMARY:", "RRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:");
    let bare: String = series
        .split_inclusive("\r\n")
        .filter(|line| !line.starts_with("ATTENDEE") && !line.starts_with("ORGANIZER"))
        .collect();
    // What the server returns once the old Series is truncated.
    let head = bare.replace("COUNT=5", "UNTIL=20261216T085959Z");
    let served_tail = series.replace("UID:invite@tca", "UID:tail@tca");
    let meeting = Meeting::new(
        &series,
        vec![
            answer("GET", "/cal/a.ics", "200 OK", &bare, Some("\"2\"")),
            answer("PUT", "/cal/a.ics", "204 No Content", "", Some("\"3\"")),
            answer("GET", "/cal/a.ics", "200 OK", &head, Some("\"3\"")),
            answer("PUT", "/cal/tail.ics", "201 Created", "", Some("\"1\"")),
            answer(
                "GET",
                "/cal/tail.ics",
                "200 OK",
                &served_tail,
                Some("\"1\""),
            ),
        ],
    );
    pending::queue_split(
        &mut lock(&meeting.store),
        &meeting.target(),
        "20261216T090000Z",
        "tail@tca",
        "/cal/tail.ics",
        Some(Changes {
            organizer: Some("mailto:me@example.com".into()),
            attendees: vec![guest("new@example.org")],
            ..Changes::default()
        }),
    )
    .unwrap();
    assert_eq!(meeting.push().conflicts, 0);
    let requests = meeting.requests();
    let tail = requests
        .iter()
        .find(|request| request.starts_with("PUT /cal/tail.ics"))
        .unwrap()
        .replace("\r\n ", "");
    assert!(tail.contains("mailto:new@example.org"), "{tail}");
    assert!(tail.contains("ORGANIZER:mailto:me@example.com"), "{tail}");
}

#[test]
fn a_reply_survives_the_organizers_update_and_writes_only_its_answer() {
    let updated = INVITATION.replace("SUMMARY:", "SEQUENCE:7\r\nLOCATION:Moved here\r\nSUMMARY:");
    let answered = updated.replace("PARTSTAT=NEEDS-ACTION", "PARTSTAT=ACCEPTED");
    let meeting = Meeting::new(
        INVITATION,
        vec![
            answer("GET", "/cal/a.ics", "200 OK", &updated, Some("\"2\"")),
            answer("PUT", "/cal/a.ics", "204 No Content", "", None),
            answer("GET", "/cal/a.ics", "200 OK", &answered, Some("\"3\"")),
        ],
    );
    pending::queue_reply(
        &lock(&meeting.store),
        &meeting.target(),
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();
    let report = meeting.push();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    let put = &meeting.requests()[1];
    let sent = put.split_once("\r\n\r\n").unwrap().1;
    assert_eq!(sent.replace("\r\n ", ""), answered);
}

#[test]
fn a_reply_to_a_cancelled_invitation_settles_silently() {
    let cancelled = INVITATION.replace("SUMMARY:", "STATUS:CANCELLED\r\nSUMMARY:");
    let meeting = Meeting::new(
        INVITATION,
        vec![answer(
            "GET",
            "/cal/a.ics",
            "200 OK",
            &cancelled,
            Some("\"2\""),
        )],
    );
    pending::queue_reply(
        &lock(&meeting.store),
        &meeting.target(),
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();
    let report = meeting.push();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    meeting.requests();
    assert!(lock(&meeting.store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_delete_of_my_event_never_reaches_an_invitation_that_took_its_place() {
    let meeting = Meeting::new(
        &hosted(),
        vec![answer(
            "GET",
            "/cal/a.ics",
            "200 OK",
            INVITATION,
            Some("\"1\""),
        )],
    );
    pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), false).unwrap();
    assert_eq!(meeting.push().conflicts, 1);
    meeting.requests();
    assert_eq!(
        meeting.only_state(),
        ChangeState::Conflict(pending::READ_ONLY.into())
    );
}

#[test]
fn a_delete_never_reaches_a_meeting_that_became_someone_elses() {
    let theirs = hosted().replace(
        "ORGANIZER:mailto:me@example.com",
        "ORGANIZER:mailto:boss@example.org",
    );
    let meeting = Meeting::new(
        &hosted(),
        // The same ETag: only the ownership guard can stop this one.
        vec![answer(
            "GET",
            "/cal/a.ics",
            "200 OK",
            &theirs,
            Some("\"1\""),
        )],
    );
    pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), false).unwrap();
    assert_eq!(meeting.push().conflicts, 1);
    meeting.requests();
    assert_eq!(
        meeting.only_state(),
        ChangeState::Conflict(pending::READ_ONLY.into())
    );
}

#[test]
fn a_refused_meeting_change_is_kept_without_reverting_the_calendar() {
    let meeting = Meeting::new(
        FAKE_EVENT,
        vec![
            answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
            answer("PUT", "/cal/a.ics", "403 Forbidden", "", None),
        ],
    );
    pending::queue_edit(
        &lock(&meeting.store),
        &meeting.target(),
        Changes {
            organizer: Some("mailto:me@example.com".into()),
            attendees: vec![guest("new@example.org")],
            ..Changes::default()
        },
    )
    .unwrap();
    let report = meeting.push();
    assert_eq!((report.conflicts, report.reverted), (1, 0), "{report:?}");
    meeting.requests();
    assert_eq!(
        meeting.only_state(),
        ChangeState::Conflict(pending::SCHEDULING_REFUSED.into())
    );
    // The guest stays on the local copy.
    let local = lock(&meeting.store)
        .local_event(meeting.cal, "a@tca")
        .unwrap()
        .unwrap();
    assert_eq!(local.event.people("").attendees.len(), 1);
}

#[test]
fn a_refused_new_meeting_stays_and_can_be_discarded() {
    let meeting = Meeting::new(
        FAKE_EVENT,
        vec![answer("PUT", "/cal/new.ics", "403 Forbidden", "", None)],
    );
    let raw = hosted().replace("invite@tca", "new@tca");
    let change = pending::queue_create(
        &mut lock(&meeting.store),
        meeting.cal,
        "/cal/new.ics",
        raw.as_bytes(),
    )
    .unwrap();
    assert_eq!(meeting.push().conflicts, 1);
    meeting.requests();
    assert!(
        lock(&meeting.store)
            .local_event(meeting.cal, "new@tca")
            .unwrap()
            .is_some()
    );
    pending::discard_change(&mut lock(&meeting.store), change).unwrap();
    assert!(
        lock(&meeting.store)
            .local_event(meeting.cal, "new@tca")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_refused_cancel_or_last_uninvite_reverts_nothing_else() {
    for cancels in [true, false] {
        let mut script = vec![answer(
            "GET",
            "/cal/a.ics",
            "200 OK",
            &hosted(),
            Some("\"1\""),
        )];
        let method = if cancels { "DELETE" } else { "PUT" };
        script.push(answer(method, "/cal/a.ics", "403 Forbidden", "", None));
        let meeting = Meeting::new(&hosted(), script);
        if cancels {
            pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), false).unwrap();
        } else {
            pending::queue_edit(
                &lock(&meeting.store),
                &meeting.target(),
                Changes {
                    attendees: vec![tca_core::ical::AttendeeChange::Remove {
                        address: "guest@example.org".into(),
                    }],
                    ..Changes::default()
                },
            )
            .unwrap();
        }
        let report = meeting.push();
        assert_eq!((report.conflicts, report.reverted), (1, 0), "{report:?}");
        meeting.requests();
        assert_eq!(
            meeting.only_state(),
            ChangeState::Conflict(pending::SCHEDULING_REFUSED.into())
        );
    }
}

#[test]
fn a_move_of_an_event_that_became_a_meeting_is_a_discardable_conflict() {
    let theirs = INVITATION.replace("invite@tca", "a@tca");
    let mine = hosted().replace("invite@tca", "a@tca");
    for (fresh, reason) in [
        (mine, pending::MEETING_CANNOT_MOVE),
        (theirs, pending::READ_ONLY),
    ] {
        // Nothing may be written: the script ends with the read.
        let meeting = Meeting::new(
            FAKE_EVENT,
            vec![answer("GET", "/cal/a.ics", "200 OK", &fresh, Some("\"2\""))],
        );
        let other = lock(&meeting.store)
            .add_calendar(meeting.creds.account, "/other/", "Other")
            .unwrap();
        pending::queue_move(
            &mut lock(&meeting.store),
            &meeting.target(),
            other,
            "/other/a.ics",
            FAKE_EVENT.as_bytes(),
            FAKE_EVENT.as_bytes(),
            None,
        )
        .unwrap();
        assert_eq!(meeting.push().conflicts, 1);
        meeting.requests();
        assert_eq!(meeting.only_state(), ChangeState::Conflict(reason.into()));
        let change = lock(&meeting.store).pending_changes().unwrap()[0].id;
        pending::discard_change(&mut lock(&meeting.store), change).unwrap();
        assert!(
            lock(&meeting.store)
                .local_event(meeting.cal, "a@tca")
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn an_answer_amended_while_the_cancellation_arrives_is_not_counted_as_sent() {
    use std::{sync::Arc, thread};

    let cancelled = INVITATION.replace("SUMMARY:", "STATUS:CANCELLED\r\nSUMMARY:");
    let server = Http::serve([Route::new("GET", "/cal/a.ics", 200, cancelled)
        .header("ETag", "\"2\"")
        .held()]);
    let (_dir, store, creds, cal) = fake_store(&server.url());
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), INVITATION.as_bytes())
        .unwrap();
    let reply = |store: &Mutex<Store>, answer: &str| {
        pending::queue_reply(
            &lock(store),
            &target(cal, "/cal/a.ics"),
            "invite@tca",
            "mailto:me@example.com",
            answer,
        )
        .unwrap()
    };
    reply(&store, "ACCEPTED");
    let store = Arc::new(store);
    let pushing = Arc::clone(&store);
    let pusher = thread::spawn(move || Sync::new().push_pending(&pushing, &creds, now()));
    server
        .arrival_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let amended = reply(&store, "TENTATIVE");
    server.release();
    assert_eq!(pusher.join().unwrap().unwrap().pushed, 0);
    assert_eq!(lock(&store).pending_changes().unwrap()[0].id, amended);
}

#[test]
fn a_resent_invitation_forces_delivery_without_a_new_version() {
    let failed = hosted().replace(
        "RSVP=TRUE:mailto:guest",
        "RSVP=TRUE;SCHEDULE-STATUS=5.1:mailto:guest",
    );
    // This server echoes the instruction back, which must not be kept.
    let echoed = hosted().replace(
        "RSVP=TRUE:mailto:guest",
        "RSVP=TRUE;SCHEDULE-FORCE-SEND=REQUEST;SCHEDULE-STATUS=1.2:mailto:guest",
    );
    let meeting = Meeting::new(
        &failed,
        vec![
            answer("GET", "/cal/a.ics", "200 OK", &failed, Some("\"1\"")),
            answer("PUT", "/cal/a.ics", "204 No Content", "", None),
            answer("GET", "/cal/a.ics", "200 OK", &echoed, Some("\"2\"")),
        ],
    );
    pending::queue_edit(
        &lock(&meeting.store),
        &meeting.target(),
        Changes {
            attendees: vec![tca_core::ical::AttendeeChange::Resend {
                address: "guest@example.org".into(),
            }],
            ..Changes::default()
        },
    )
    .unwrap();
    assert_eq!(meeting.push().pushed, 1);
    let put = meeting.requests()[1].replace("\r\n ", "");
    assert!(
        put.contains("RSVP=TRUE;SCHEDULE-FORCE-SEND=REQUEST:mailto:guest"),
        "{put}"
    );
    assert!(!put.contains("SEQUENCE"), "{put}");
    let kept = lock(&meeting.store)
        .server_copy(meeting.cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    let kept = String::from_utf8(kept.raw).unwrap().replace("\r\n ", "");
    assert!(!kept.contains("FORCE-SEND"), "{kept}");
    assert!(kept.contains("SCHEDULE-STATUS=1.2"), "{kept}");
}

#[test]
fn an_ignored_resend_is_a_conflict_not_a_success() {
    let failed = hosted().replace(
        "RSVP=TRUE:mailto:guest",
        "RSVP=TRUE;SCHEDULE-STATUS=5.1:mailto:guest",
    );
    // The same failure back, no word at all, or the attendee gone.
    let gone = hosted().replace("guest@", "other@");
    for stored in [failed.clone(), hosted(), gone] {
        let meeting = Meeting::new(
            &failed,
            vec![
                answer("GET", "/cal/a.ics", "200 OK", &failed, Some("\"1\"")),
                answer("PUT", "/cal/a.ics", "204 No Content", "", None),
                answer("GET", "/cal/a.ics", "200 OK", &stored, Some("\"2\"")),
            ],
        );
        pending::queue_edit(
            &lock(&meeting.store),
            &meeting.target(),
            Changes {
                attendees: vec![tca_core::ical::AttendeeChange::Resend {
                    address: "guest@example.org".into(),
                }],
                ..Changes::default()
            },
        )
        .unwrap();
        assert_eq!(meeting.push().conflicts, 1);
        meeting.requests();
        assert_eq!(
            meeting.only_state(),
            ChangeState::Conflict(pending::INVITATION_NOT_RESENT.into())
        );
    }
}

#[test]
fn a_resend_behind_a_receipt_settles_once_the_server_reports_it() {
    let with = |status: &str| {
        hosted().replace(
            "RSVP=TRUE:mailto:guest",
            &format!("RSVP=TRUE;SCHEDULE-STATUS={status}:mailto:guest"),
        )
    };
    // The old failure may be the copy from before the write: no verdict yet.
    for (stored, pushed, deferred) in [(with("1.1"), 1, 0), (with("5.1"), 0, 1)] {
        let mut script = vec![holding(&with("5.1"), "\"1\"")];
        script.extend(put_answered_by_a_receipt());
        script.push(holding(&stored, "\"2\""));
        let meeting = Meeting::new(&with("5.1"), script);
        pending::queue_edit(
            &lock(&meeting.store),
            &meeting.target(),
            Changes {
                attendees: vec![tca_core::ical::AttendeeChange::Resend {
                    address: "guest@example.org".into(),
                }],
                ..Changes::default()
            },
        )
        .unwrap();
        let report = meeting.push();
        assert_eq!(
            (report.pushed, report.deferred, report.conflicts),
            (pushed, deferred, 0)
        );
    }
}

#[test]
fn a_resend_for_one_occurrence_reads_its_status_however_the_server_spells_it() {
    let event = |start: &str, more: &str, status: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:{start}\r\nDURATION:PT30M\r\n{more}\r\nSUMMARY:Hosted\r\n\
             ORGANIZER:mailto:me@example.com\r\n\
             ATTENDEE{status}:mailto:guest@example.org\r\nEND:VEVENT\r\n"
        )
    };
    let series = |id: &str, status: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{}{}END:VCALENDAR\r\n",
            event("20270104T100000Z", "RRULE:FREQ=DAILY;COUNT=3", ""),
            event(
                "20270105T110000Z",
                id,
                &format!(";SCHEDULE-STATUS={status}")
            ),
        )
    };
    let failed = series("RECURRENCE-ID:20270105T100000Z", "5.1");
    let sent = series("RECURRENCE-ID;TZID=Europe/Berlin:20270105T110000", "1.1");
    let meeting = Meeting::new(
        &failed,
        vec![
            answer("GET", "/cal/a.ics", "200 OK", &failed, Some("\"1\"")),
            answer("PUT", "/cal/a.ics", "204 No Content", "", None),
            answer("GET", "/cal/a.ics", "200 OK", &sent, Some("\"2\"")),
        ],
    );
    pending::queue_override(
        &lock(&meeting.store),
        &meeting.target(),
        "20270105T100000Z",
        Changes {
            attendees: vec![tca_core::ical::AttendeeChange::Resend {
                address: "guest@example.org".into(),
            }],
            ..Changes::default()
        },
    )
    .unwrap();
    let report = meeting.push();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
}

#[test]
fn an_organizer_update_that_loses_the_race_replays_over_the_new_copy() {
    let answered = hosted().replace("PARTSTAT=NEEDS-ACTION", "PARTSTAT=ACCEPTED");
    let stored = answered.replace("SUMMARY:", "SEQUENCE:1\r\nLOCATION:Room 2\r\nSUMMARY:");
    let meeting = Meeting::new(
        &hosted(),
        vec![
            answer("GET", "/cal/a.ics", "200 OK", &hosted(), Some("\"1\"")),
            // The guest's answer lands in between.
            answer("PUT", "/cal/a.ics", "412 Precondition Failed", "", None),
            answer("GET", "/cal/a.ics", "200 OK", &answered, Some("\"2\"")),
            answer("PUT", "/cal/a.ics", "204 No Content", "", None),
            answer("GET", "/cal/a.ics", "200 OK", &stored, Some("\"3\"")),
        ],
    );
    pending::queue_edit(
        &lock(&meeting.store),
        &meeting.target(),
        Changes {
            location: Some("Room 2".into()),
            ..Changes::default()
        },
    )
    .unwrap();
    let report = meeting.push();
    assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
    let second = meeting.requests()[3].replace("\r\n ", "");
    assert!(second.contains("PARTSTAT=ACCEPTED"), "{second}");
    assert!(second.contains("LOCATION:Room 2"), "{second}");
    assert!(second.contains("SEQUENCE:1\r\n"), "{second}");
}

#[test]
fn an_organizers_cancel_checks_the_etag_itself() {
    // SOGo ignores If-Match on DELETE, so a changed copy must stop the
    // delete before it is sent, and an unchanged one goes out once.
    for (etag, cancels) in [("\"1\"", true), ("\"2\"", false)] {
        let etag: &'static str = etag;
        let mut script = vec![answer("GET", "/cal/a.ics", "200 OK", &hosted(), Some(etag))];
        if cancels {
            script.push(answer("DELETE", "/cal/a.ics", "204 No Content", "", None));
        }
        let meeting = Meeting::new(&hosted(), script);
        pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), false).unwrap();
        let report = meeting.push();
        meeting.requests();
        if cancels {
            assert_eq!((report.pushed, report.conflicts), (1, 0), "{report:?}");
        } else {
            assert_eq!((report.pushed, report.conflicts), (0, 1), "{report:?}");
            assert_eq!(
                meeting.only_state(),
                ChangeState::Conflict(pending::DELETE_RACES_EDIT.into())
            );
        }
    }
}

// A delete, and the answers a server may give it.

/// Pushes the delete of a plain Event against `script`, `force`d when the
/// user already chose to delete it anyway.
fn deleted_event(force: bool, script: Vec<Exchange>) -> (Meeting, tca_core::sync::PushReport) {
    let world = Meeting::new(FAKE_EVENT, script);
    let change = pending::queue_delete(&mut lock(&world.store), &world.target(), false)
        .unwrap()
        .unwrap();
    if force {
        pending::resolve_delete_anyway(&lock(&world.store), change).unwrap();
    }
    let report = world.push();
    (world, report)
}

fn there(etag: &'static str) -> Exchange {
    holding(FAKE_EVENT, etag)
}

fn delete_answered(status: &'static str) -> Exchange {
    answer("DELETE", "/cal/a.ics", status, "", None)
}

/// Redirected to a receipt that fails: whether the delete happened is open.
fn delete_answered_by_a_failing_receipt() -> [Exchange; 2] {
    let mut redirect = delete_answered("303 See Other");
    redirect.headers = vec![("Location", "/receipt")];
    [
        redirect,
        answer("GET", "/receipt", "409 Conflict", "", None),
    ]
}

#[test]
fn a_delete_of_an_event_someone_else_deleted_meanwhile_has_landed() {
    let (world, report) = deleted_event(
        false,
        vec![there("\"1\""), delete_answered("404 Not Found")],
    );
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (1, 0, 0)
    );
    world.assert_deleted();
}

#[test]
fn an_uncertain_delete_lands_once_the_event_reads_as_gone() {
    let mut script = vec![there("\"1\"")];
    script.extend(delete_answered_by_a_failing_receipt());
    script.push(answer("GET", "/cal/a.ics", "404 Not Found", "", None));
    let (world, report) = deleted_event(false, script);
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (1, 0, 0)
    );
    world.assert_deleted();
}

#[test]
fn an_uncertain_delete_that_cannot_be_checked_is_tried_again_later() {
    let mut script = vec![there("\"1\"")];
    script.extend(delete_answered_by_a_failing_receipt());
    script.push(answer(
        "GET",
        "/cal/a.ics",
        "500 Internal Server Error",
        "",
        None,
    ));
    let (world, report) = deleted_event(false, script);
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 1)
    );
    assert_eq!(world.only_state(), ChangeState::Pending);
    assert_eq!(world.requests().len(), 4, "the Event was read back");
}

#[test]
fn a_delete_overtaken_by_an_edit_asks_the_user() {
    let (world, report) = deleted_event(
        false,
        vec![there("\"1\""), delete_answered("412 Precondition Failed")],
    );
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 1, 0)
    );
    assert_eq!(
        world.only_state(),
        ChangeState::Conflict(pending::DELETE_RACES_EDIT.into())
    );
    assert_eq!(world.requests().len(), 2, "the server refused the DELETE");
}

#[test]
fn a_delete_the_user_insists_on_follows_the_edits_that_overtake_it() {
    let (world, report) = deleted_event(
        true,
        vec![
            there("\"2\""),
            delete_answered("412 Precondition Failed"),
            there("\"3\""),
            delete_answered("204 No Content"),
        ],
    );
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (1, 0, 0)
    );
    world.assert_deleted();
    let requests = world.requests();
    assert!(requests[1].contains("\"2\""), "{}", requests[1]);
    assert!(requests[3].contains("\"3\""), "{}", requests[3]);
}

#[test]
fn a_delete_overtaken_again_and_again_waits_for_a_later_sync() {
    let overtaken = || [there("\"2\""), delete_answered("412 Precondition Failed")];
    let script = [overtaken(), overtaken(), overtaken()];
    let (world, report) = deleted_event(true, script.into_iter().flatten().collect());
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 1)
    );
    assert_eq!(world.only_state(), ChangeState::Pending);
    assert_eq!(world.requests().len(), 6);
}

/// Without an address to tell the user by, tca can't know whose meeting the
/// server holds now, so it leaves it alone.
#[test]
fn a_meeting_is_not_deleted_while_the_account_has_no_address() {
    let (base, _requests, extra, _guard) = scripted(vec![answer(
        "GET",
        "/cal/a.ics",
        "200 OK",
        INVITATION,
        Some("\"1\""),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: base.clone(),
            username: "fake".into(),
            email_address: String::new(),
        })
        .unwrap();
    let cal = store.add_calendar(account, "/cal/", "Fake").unwrap();
    store
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), INVITATION.as_bytes())
        .unwrap();
    let store = Mutex::new(store);
    pending::queue_delete(&mut lock(&store), &target(cal, "/cal/a.ics"), true).unwrap();
    let creds = Credentials {
        account,
        base_url: base,
        username: "fake".into(),
        password: "fake".into(),
    };

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 1, 0)
    );
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].state,
        ChangeState::Conflict(pending::READ_ONLY.into())
    );
    assert!(extra.try_recv().is_err(), "no DELETE was sent");
}

#[test]
fn a_delete_taken_back_while_the_event_is_read_is_not_sent() {
    let (base, server) = threaded_fake(vec![HeldStep {
        hold: true,
        ..held_step("GET /cal/a.ics", "200 OK", FAKE_EVENT, "\"1\"")
    }]);
    let (dir, store, creds, cal) = fake_store(&base);
    let change = pending::queue_delete(&mut lock(&store), &target(cal, "/cal/a.ics"), false)
        .unwrap()
        .unwrap();
    let report = std::thread::scope(|scope| {
        let push = scope.spawn(|| Sync::new().push_pending(&store, &creds, now()).unwrap());
        server
            .arrival_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        lock(&other_process(&dir)).remove_change(change).unwrap();
        server.release();
        push.join().unwrap()
    });
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 0)
    );
    assert!(server.unscripted().is_err(), "no DELETE was sent");
}

// An edit or a Reply, and the answers a server may give it.

/// `INVITATION` as the server has it, for a user who answers "accepted";
/// `resend` when that answer is stored but its delivery failed.
fn replying(resend: bool, copy: &str, script: Vec<Exchange>) -> Meeting {
    let world = Meeting::new(copy, script);
    let queue = if resend {
        pending::queue_reply_resend
    } else {
        pending::queue_reply
    };
    queue(
        &lock(&world.store),
        &world.target(),
        "invite@tca",
        "mailto:me@example.com",
        "ACCEPTED",
    )
    .unwrap();
    world
}

/// The write answered by a redirect to a receipt: whether it landed is open.
fn put_answered_by_a_receipt() -> [Exchange; 2] {
    let mut redirect = answer("PUT", "/cal/a.ics", "303 See Other", "", None);
    redirect.headers = vec![("Location", "/receipt")];
    [redirect, answer("GET", "/receipt", "200 OK", "", None)]
}

fn holding(body: &str, etag: &'static str) -> Exchange {
    answer("GET", "/cal/a.ics", "200 OK", body, Some(etag))
}

#[test]
fn a_reply_the_server_took_but_did_not_store_is_reported_failed() {
    let world = replying(
        false,
        INVITATION,
        vec![
            holding(INVITATION, "\"1\""),
            answer("PUT", "/cal/a.ics", "204 No Content", "", None),
            holding(INVITATION, "\"2\""),
        ],
    );
    let report = world.push();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 1, 0)
    );
    assert_eq!(world.requests().len(), 3);
    assert_eq!(
        world.only_state(),
        ChangeState::Conflict(pending::REPLY_NOT_STORED.into())
    );
}

/// Behind a receipt, the old copy may just be the one from before the write.
#[test]
fn a_reply_behind_a_receipt_waits_until_the_server_shows_it() {
    let failed = answered_invitation("5.1");
    for (resend, copy) in [(false, INVITATION), (true, failed.as_str())] {
        let mut script = vec![holding(copy, "\"1\"")];
        script.extend(put_answered_by_a_receipt());
        script.push(holding(copy, "\"1\""));
        let world = replying(resend, copy, script);
        let report = world.push();
        assert_eq!(
            (report.pushed, report.conflicts, report.deferred),
            (0, 0, 1)
        );
        assert_eq!(world.requests().len(), 4);
        assert_eq!(world.only_state(), ChangeState::Pending);
    }
}

/// The refusal is about this Reply, not about the Calendar: other changes in
/// it stay.
#[test]
fn a_refused_reply_fails_alone() {
    let world = replying(
        false,
        INVITATION,
        vec![
            holding(INVITATION, "\"1\""),
            answer("PUT", "/cal/a.ics", "403 Forbidden", "", None),
            answer("PUT", "/cal/b.ics", "500 Internal Server Error", "", None),
        ],
    );
    pending::queue_create(
        &mut lock(&world.store),
        world.cal,
        "/cal/b.ics",
        &event("b@tca"),
    )
    .unwrap();
    let report = world.push();
    assert_eq!((report.pushed, report.conflicts), (0, 1));
    let states: Vec<_> = lock(&world.store)
        .pending_changes()
        .unwrap()
        .into_iter()
        .map(|change| change.state)
        .collect();
    assert_eq!(
        states,
        [
            ChangeState::Conflict(pending::REPLY_REFUSED.into()),
            ChangeState::Pending
        ]
    );
}

#[test]
fn a_reply_cannot_be_sent_again_once_the_invitation_names_no_organizer() {
    let failed = answered_invitation("5.1");
    let orphaned = failed.replace(
        "ORGANIZER;SCHEDULE-STATUS=5.1:mailto:boss@example.org\r\n",
        "",
    );
    assert_ne!(orphaned, failed);
    let world = replying(true, &failed, vec![holding(&orphaned, "\"2\"")]);
    let report = world.push();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 1, 0)
    );
    assert_eq!(world.requests().len(), 1, "nothing was written");
    assert_eq!(
        world.only_state(),
        ChangeState::Conflict(pending::REPLY_NOT_RESENT.into())
    );
}

#[test]
fn an_edit_is_not_written_over_a_copy_that_cannot_be_read() {
    let world = Meeting::new(FAKE_EVENT, vec![holding("not a calendar", "\"2\"")]);
    pending::queue_retitle(&lock(&world.store), &world.target(), "Daily").unwrap();
    let report = world.push();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 1, 0)
    );
    assert_eq!(world.requests().len(), 1);
    assert_eq!(
        world.only_state(),
        ChangeState::Conflict(pending::UNREADABLE_COPY.into())
    );
}

/// What a Reply's read-back says about the server: whether it reports a
/// delivery at all. A copy without the answer says nothing.
#[test]
fn a_reply_learns_whether_the_server_reports_deliveries() {
    let silent = answered_invitation("1.2").replace(";SCHEDULE-STATUS=1.2", "");
    for (stored, learned) in [
        (answered_invitation("1.2"), Some(true)),
        (silent, Some(false)),
        (INVITATION.to_owned(), None),
    ] {
        let world = replying(
            false,
            INVITATION,
            vec![
                holding(INVITATION, "\"1\""),
                answer("PUT", "/cal/a.ics", "204 No Content", "", None),
                holding(&stored, "\"2\""),
            ],
        );
        world.push();
        assert_eq!(world.requests().len(), 3);
        let accounts = lock(&world.store).accounts().unwrap();
        assert_eq!(accounts[0].schedule_status_written, learned);
    }
}

#[test]
fn an_edit_of_an_occurrence_the_server_dropped_asks_the_user() {
    let dropped = SERIES.replace(
        "EXDATE:20270119T090000Z",
        "EXDATE:20270119T090000Z,20270126T090000Z",
    );
    let world = Meeting::new(SERIES, vec![holding(&dropped, "\"2\"")]);
    pending::queue_override(
        &lock(&world.store),
        &world.target(),
        "20270126T090000",
        Changes {
            summary: Some("Only this".into()),
            ..Changes::default()
        },
    )
    .unwrap();
    let report = world.push();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 1, 0)
    );
    assert_eq!(world.requests().len(), 1, "nothing was written");
    assert_eq!(
        world.only_state(),
        ChangeState::Conflict(pending::OCCURRENCE_GONE.into())
    );
}

/// `SERIES` after somebody made it a single Event.
fn one_off_series() -> String {
    let body = SERIES
        .replace("RRULE:FREQ=WEEKLY;COUNT=6\r\n", "")
        .replace("20270105T", "20270202T");
    assert!(!body.contains("RRULE"));
    body
}

/// `SERIES` in a time zone nobody knows.
fn unplaced_series() -> String {
    let body = SERIES
        .replace(
            "DTSTART:20270105T090000Z",
            "DTSTART;TZID=Nowhere:20270105T090000",
        )
        .replace(
            "DTEND:20270105T093000Z",
            "DTEND;TZID=Nowhere:20270105T093000",
        );
    assert!(body.contains("TZID=Nowhere"));
    body
}

/// Ending a Series at an Occurrence, once the server's copy no longer has it
/// or has times nobody can place.
#[test]
fn a_series_is_not_ended_where_the_server_no_longer_has_the_occurrence() {
    for (copy, reason) in [
        (one_off_series(), pending::OCCURRENCE_GONE),
        (unplaced_series(), pending::UNREADABLE_COPY),
    ] {
        let world = Meeting::new(SERIES, vec![holding(&copy, "\"2\"")]);
        pending::queue_truncate(&lock(&world.store), &world.target(), "20270126T090000").unwrap();
        let report = world.push();
        assert_eq!(
            (report.pushed, report.conflicts, report.deferred),
            (0, 1, 0)
        );
        assert_eq!(world.requests().len(), 1, "nothing was written");
        assert_eq!(world.only_state(), ChangeState::Conflict(reason.into()));
    }
}

#[test]
fn an_edit_taken_back_while_the_event_is_read_is_not_sent() {
    let (base, server) = threaded_fake(vec![HeldStep {
        hold: true,
        ..held_step("GET /cal/a.ics", "200 OK", FAKE_EVENT, "\"1\"")
    }]);
    let (dir, store, creds, cal) = fake_store(&base);
    let change =
        pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Daily").unwrap();
    let report = std::thread::scope(|scope| {
        let push = scope.spawn(|| Sync::new().push_pending(&store, &creds, now()).unwrap());
        server
            .arrival_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        lock(&other_process(&dir)).remove_change(change).unwrap();
        server.release();
        push.join().unwrap()
    });
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 0)
    );
    assert!(server.unscripted().is_err(), "no PUT was sent");
}

// A Split, and the answers a server may give it.

/// A Split of `SERIES` from 26 January on, its new Series at `/cal/tail.ics`.
fn splitting(changes: Option<Changes>, script: Vec<Exchange>) -> Meeting {
    let world = Meeting::new(SERIES, script);
    pending::queue_split(
        &mut lock(&world.store),
        &world.target(),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        changes,
    )
    .unwrap();
    world
}

fn put(path: &'static str, status: &'static str) -> Exchange {
    answer("PUT", path, status, "", None)
}

fn tail_holding(body: &str) -> Exchange {
    answer("GET", "/cal/tail.ics", "200 OK", body, Some("\"3\""))
}

/// The truncate, up to a read-back that shows it.
fn truncated() -> Vec<Exchange> {
    vec![
        holding(SERIES, "\"1\""),
        put("/cal/a.ics", "204 No Content"),
        holding(&truncated_series_body(), "\"2\""),
    ]
}

/// The new Series still waits in the Store, not on the server.
fn assert_tail_waits(store: &Mutex<Store>, cal: CalendarId) {
    let tail = lock(store).server_copy(cal, "/cal/tail.ics").unwrap();
    assert!(tail.is_some_and(|tail| tail.local && !tail.deleted));
}

#[test]
fn a_split_is_not_sent_over_a_copy_it_no_longer_fits() {
    for (copy, reason) in [
        ("not a calendar".to_owned(), pending::UNREADABLE_COPY),
        (unplaced_series(), pending::UNREADABLE_COPY),
        (one_off_series(), pending::EVENT_GONE),
    ] {
        let world = splitting(None, vec![holding(&copy, "\"2\"")]);
        let report = world.push();
        assert_eq!(
            (report.pushed, report.conflicts, report.deferred),
            (0, 1, 0)
        );
        assert_eq!(world.requests().len(), 1, "nothing was written");
        assert_eq!(world.only_state(), ChangeState::Conflict(reason.into()));
        assert_tail_waits(&world.store, world.cal);
    }
}

/// The new Series was to move by a day, which a rule on the fourth Tuesday of
/// a month can't follow.
#[test]
fn a_split_is_not_sent_once_its_edit_does_not_fit_the_new_rule() {
    let ruled = SERIES.replace(
        "RRULE:FREQ=WEEKLY;COUNT=6",
        "RRULE:FREQ=MONTHLY;BYDAY=1TU,4TU;COUNT=6",
    );
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    let changes = Changes {
        times: Some((at("2027-01-27T09:00:00Z"), at("2027-01-27T09:30:00Z"))),
        ..Default::default()
    };
    let world = splitting(Some(changes), vec![holding(&ruled, "\"2\"")]);
    let report = world.push();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 1, 0)
    );
    assert_eq!(world.requests().len(), 1, "nothing was written");
    assert_eq!(
        world.only_state(),
        ChangeState::Conflict(pending::EDIT_NO_LONGER_APPLIES.into())
    );
}

/// The Series can't be read, or has no ETag to guard the write.
#[test]
fn a_split_waits_until_its_series_can_be_written_safely() {
    for (answered, no_validator) in [
        (
            answer("GET", "/cal/a.ics", "500 Internal Server Error", "", None),
            0,
        ),
        (answer("GET", "/cal/a.ics", "200 OK", SERIES, None), 1),
    ] {
        let world = splitting(None, vec![answered]);
        let report = world.push();
        assert_eq!((report.pushed, report.conflicts), (0, 0));
        assert_eq!((report.deferred, report.no_validator), (1, no_validator));
        assert_eq!(world.requests().len(), 1, "nothing was written");
        assert_eq!(world.only_state(), ChangeState::Pending);
        assert_eq!(split_phase(&world.store), "none");
        assert_tail_waits(&world.store, world.cal);
    }
}

#[test]
fn a_split_whose_truncate_is_refused_can_be_discarded() {
    let world = splitting(
        None,
        vec![
            holding(SERIES, "\"1\""),
            put("/cal/a.ics", "400 Bad Request"),
        ],
    );
    let report = world.push();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 1, 0)
    );
    assert_eq!(
        world.only_state(),
        ChangeState::Conflict(pending::rejected(400))
    );
    let change = lock(&world.store).pending_changes().unwrap()[0].id;
    pending::discard_change(&mut lock(&world.store), change).unwrap();
    assert!(lock(&world.store).pending_changes().unwrap().is_empty());
}

/// The truncate is known to have landed, but the Series is gone at the
/// read-back: the new one is uploaded by a later sync.
#[test]
fn a_split_whose_series_vanishes_behind_the_truncate_waits() {
    let mut script = truncated();
    script[2] = answer("GET", "/cal/a.ics", "404 Not Found", "", None);
    let world = splitting(None, script);
    let report = world.push();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 1)
    );
    assert_eq!(world.requests().len(), 3);
    assert_eq!(split_phase(&world.store), "confirmed");
    assert_tail_waits(&world.store, world.cal);
}

/// Another client put the whole Series back before the new one was uploaded.
#[test]
fn a_split_truncates_again_once_the_series_got_its_occurrences_back() {
    let mut script = truncated();
    script[2] = answer("GET", "/cal/a.ics", "500 Internal Server Error", "", None);
    script.extend(truncated());
    script.push(put("/cal/tail.ics", "201 Created"));
    script.push(tail_holding(&tail_series_body()));
    let world = splitting(None, script);
    assert_eq!(world.push().deferred, 1);
    assert_eq!(split_phase(&world.store), "confirmed");
    let later = now()
        .checked_add(jiff::SignedDuration::from_secs(31))
        .unwrap();
    let report = Sync::new()
        .push_pending(&world.store, &world.creds, later)
        .unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let seen = world.requests();
    assert!(seen[4].contains("UNTIL=20270119T090000Z"), "{}", seen[4]);
    assert!(lock(&world.store).pending_changes().unwrap().is_empty());
}

#[test]
fn a_split_whose_new_series_met_another_event_asks_the_user() {
    let foreign = tail_series_body().replace("tail@tca", "other@tca");
    // Taken before the upload, or right behind it.
    for status in ["412 Precondition Failed", "201 Created"] {
        let mut script = truncated();
        script.push(put("/cal/tail.ics", status));
        script.push(tail_holding(&foreign));
        let world = splitting(None, script);
        let report = world.push();
        assert_eq!(
            (report.pushed, report.conflicts, report.deferred),
            (0, 1, 0)
        );
        assert_eq!(
            world.only_state(),
            ChangeState::Conflict(pending::rejected(412))
        );
        assert_tail_waits(&world.store, world.cal);
    }
}

#[test]
fn a_split_adopts_the_new_series_an_earlier_upload_left() {
    let mut script = truncated();
    script.push(put("/cal/tail.ics", "412 Precondition Failed"));
    script.push(tail_holding(&tail_series_body()));
    let world = splitting(None, script);
    let report = world.push();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (1, 0, 0)
    );
    assert!(lock(&world.store).pending_changes().unwrap().is_empty());
    let tail = lock(&world.store)
        .server_copy(world.cal, "/cal/tail.ics")
        .unwrap()
        .unwrap();
    assert!(!tail.local && !tail.deleted);
}

/// Pushes what is queued and does `meanwhile` while the server holds an answer
/// back.
fn pushed_while(
    store: &Mutex<Store>,
    creds: &Credentials,
    server: &support::Handle,
    at: Timestamp,
    meanwhile: impl FnOnce(),
) -> tca_core::sync::PushReport {
    std::thread::scope(|scope| {
        let push = scope.spawn(|| Sync::new().push_pending(store, creds, at).unwrap());
        server
            .arrival_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        meanwhile();
        server.release();
        push.join().unwrap()
    })
}

/// Taken back while the Series is read, while it is written, or while a
/// Series already truncated turns out to be gone.
#[test]
fn a_split_taken_back_while_it_is_pushed_uploads_no_new_series() {
    let read = || held_step("GET /cal/series.ics", "200 OK", SERIES, "\"1\"");
    let written = || held_step("PUT /cal/series.ics", "204 No Content", "", "\"2\"");
    let held = |step| HeldStep { hold: true, ..step };
    let unread = held_step("GET /cal/series.ics", "500 Internal Server Error", "", "");
    let gone = held_step("GET /cal/series.ics", "404 Not Found", "", "");
    for (first, steps) in [
        (false, vec![held(read())]),
        (false, vec![read(), held(written())]),
        (true, vec![read(), written(), unread, held(gone)]),
    ] {
        let (base, server) = threaded_fake(steps);
        let (dir, store, creds, cal) = fake_store(&base);
        setup_series_split(&store, cal);
        let mut at = now();
        if first {
            Sync::new().push_pending(&store, &creds, at).unwrap();
            assert_eq!(split_phase(&store), "confirmed");
            at = at.checked_add(jiff::SignedDuration::from_secs(31)).unwrap();
        }
        let change = lock(&store).pending_changes().unwrap()[0].id;
        let report = pushed_while(&store, &creds, &server, at, || {
            lock(&other_process(&dir)).remove_change(change).unwrap();
        });
        assert_eq!(
            (report.pushed, report.conflicts, report.deferred),
            (0, 0, 0)
        );
        assert!(server.unscripted().is_err(), "no new Series was sent");
    }
}

/// Another process pushes the same Split meanwhile and is refused each time:
/// the first one's truncate landed all the same, so it finishes.
#[test]
fn a_split_overtaken_by_another_process_finishes_once_its_truncate_landed() {
    let read = || held_step("GET /cal/series.ics", "200 OK", SERIES, "\"1\"");
    let refused = || held_step("PUT /cal/series.ics", "412 Precondition Failed", "", "");
    let truncated = truncated_series_body();
    let tail = tail_series_body();
    let (base, server) = threaded_fake(vec![
        read(),
        HeldStep {
            hold: true,
            ..held_step("PUT /cal/series.ics", "204 No Content", "", "\"2\"")
        },
        read(),
        refused(),
        read(),
        refused(),
        read(),
        refused(),
        held_step("GET /cal/series.ics", "200 OK", &truncated, "\"2\""),
        held_step("PUT /cal/tail.ics", "201 Created", "", "\"3\""),
        held_step("GET /cal/tail.ics", "200 OK", &tail, "\"3\""),
    ]);
    let (dir, store, creds, cal) = fake_store(&base);
    setup_series_split(&store, cal);
    let report = pushed_while(&store, &creds, &server, now(), || {
        let other = Sync::new()
            .push_pending(&other_process(&dir), &creds, now())
            .unwrap();
        assert_eq!((other.pushed, other.conflicts), (0, 1));
    });
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    assert!(lock(&store).pending_changes().unwrap().is_empty());
}

// A Move, and the answers a server may give it.

/// Whatever the push had done by then, it goes no further: the source is not
/// deleted, and nothing more is uploaded. A later edit of the source no longer
/// waits behind the Move.
#[test]
fn a_move_taken_back_while_it_is_pushed_leaves_the_source_alone() {
    use tca_core::intent::SplitPhase::{self, Attempted, Confirmed};
    let foreign = FAKE_EVENT.replace("a@tca", "other@tca");
    let source = |body: &str| held_step("GET /cal/a.ics", "200 OK", body, "\"1\"");
    let no_source = || held_step("GET /cal/a.ics", "404 Not Found", "", "");
    let there = |body: &str| held_step("GET /cal2/a.ics", "200 OK", body, "\"2\"");
    let not_there = || held_step("GET /cal2/a.ics", "404 Not Found", "", "");
    let put = |status| held_step("PUT /cal2/a.ics", status, "", "\"2\"");
    // The phase an earlier push left, whether the store knows the copy it
    // made, and the Move's requests: the last answer is held back.
    let cases: Vec<(Option<SplitPhase>, bool, Vec<HeldStep>)> = vec![
        (None, false, vec![source(FAKE_EVENT)]),
        (
            None,
            false,
            vec![source(FAKE_EVENT), put("201 Created"), there(FAKE_EVENT)],
        ),
        (
            None,
            false,
            vec![source(FAKE_EVENT), put("201 Created"), there(&foreign)],
        ),
        (None, false, vec![source(FAKE_EVENT), put("403 Forbidden")]),
        (
            None,
            false,
            vec![
                source(FAKE_EVENT),
                put("412 Precondition Failed"),
                there(FAKE_EVENT),
            ],
        ),
        (
            None,
            false,
            vec![
                source(FAKE_EVENT),
                put("412 Precondition Failed"),
                there(&foreign),
            ],
        ),
        (Some(Confirmed), true, vec![not_there()]),
        (Some(Attempted), true, vec![there(FAKE_EVENT)]),
        (
            Some(Attempted),
            false,
            vec![not_there(), source(FAKE_EVENT)],
        ),
        (
            Some(Attempted),
            false,
            vec![not_there(), no_source(), there(FAKE_EVENT)],
        ),
    ];
    for (case, (phase, known, mut steps)) in cases.into_iter().enumerate() {
        steps.last_mut().unwrap().hold = true;
        steps.push(held_step(
            "GET /cal/a.ics",
            "500 Internal Server Error",
            "",
            "",
        ));
        let expected = steps.len();
        let (base, server) = threaded_fake(steps);
        let (dir, store, creds, source, target_calendar, change) = move_store(&base);
        pending::queue_retitle(&lock(&store), &target(source, "/cal/a.ics"), "Daily").unwrap();
        if let Some(phase) = phase {
            set_move_phase(&store, change, target_calendar, phase, Some("\"1\""));
            if known {
                lock(&store)
                    .record_server_copy(
                        target_calendar,
                        "/cal2/a.ics",
                        Some("\"2\""),
                        FAKE_EVENT.as_bytes(),
                    )
                    .unwrap();
            } else {
                lock(&store)
                    .remove_resource(target_calendar, "/cal2/a.ics")
                    .unwrap();
            }
        }
        let report = pushed_while(&store, &creds, &server, now(), || {
            lock(&other_process(&dir)).remove_change(change).unwrap();
        });
        assert_eq!(
            (report.pushed, report.conflicts, report.deferred),
            (0, 0, 1),
            "case {case}"
        );
        let requests = std::iter::from_fn(|| server.try_recv().ok()).count();
        assert_eq!(requests, expected, "case {case}");
        assert!(server.unscripted().is_err(), "case {case}");
    }
}

/// Something is at the destination already, but the server doesn't show what:
/// the Move stays claimed, since it may be its own copy.
#[test]
fn a_move_whose_taken_destination_cannot_be_read_waits() {
    let (base, requests, extra, _guard) = scripted(vec![
        answer("GET", "/cal/a.ics", "200 OK", FAKE_EVENT, Some("\"1\"")),
        answer("PUT", "/cal2/a.ics", "412 Precondition Failed", "", None),
        answer("GET", "/cal2/a.ics", "500 Internal Server Error", "", None),
    ]);
    let (_dir, store, creds, _source, _target_calendar, change) = move_store(&base);
    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(
        (report.pushed, report.conflicts, report.deferred),
        (0, 0, 1)
    );
    assert_eq!(
        stored_move_phase(&store, change),
        tca_core::intent::SplitPhase::Attempted
    );
    assert_eq!(requests.recv().unwrap().len(), 3);
    assert!(extra.try_recv().is_err(), "the source was not deleted");
}

/// Leaves the Event's only change in Conflict for `reason`.
fn conflicted(store: &Mutex<Store>, reason: &str) {
    let store = lock(store);
    let changes = store.pending_changes().unwrap();
    store
        .mark_conflict(changes.last().unwrap().id, reason)
        .unwrap();
}

#[test]
fn a_delete_drops_the_conflict_nobody_can_settle_any_more() {
    let resend = |store: &Store, target: &Target| {
        let changes = Changes {
            attendees: vec![tca_core::ical::AttendeeChange::Resend {
                address: "guest@example.org".into(),
            }],
            ..Changes::default()
        };
        pending::queue_edit(store, target, changes).unwrap();
    };
    let retitle = |store: &Store, target: &Target| {
        pending::queue_retitle(store, target, "Mine").unwrap();
    };
    let reply = |store: &Store, target: &Target| {
        pending::queue_reply(store, target, "m@tca", "mailto:me@example.com", "ACCEPTED").unwrap();
    };
    type Queue<'a> = &'a dyn Fn(&Store, &Target);
    let cases: [(Queue<'_>, &str); 3] = [
        (&resend, pending::INVITATION_NOT_RESENT),
        (&retitle, pending::SCHEDULING_REFUSED),
        (&reply, pending::REPLY_NOT_RESENT),
    ];
    for (queue, reason) in cases {
        let meeting = Meeting::new(
            &hosted(),
            vec![
                answer("GET", "/cal/a.ics", "200 OK", &hosted(), Some("\"1\"")),
                answer("DELETE", "/cal/a.ics", "204 No Content", "", None),
            ],
        );
        queue(&lock(&meeting.store), &meeting.target());
        conflicted(&meeting.store, reason);
        pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), false).unwrap();

        let report = meeting.push();
        assert_eq!((report.pushed, report.deferred), (1, 0), "{reason}");
        meeting.assert_deleted();
    }
}

#[test]
fn a_conflict_stays_while_no_delete_of_its_own_event_waits() {
    let other: &'static str =
        Box::leak(String::from_utf8(event("b@tca")).unwrap().into_boxed_str());
    let (base, _requests, _extra, _guard) = scripted(vec![
        answer("GET", "/cal/b.ics", "200 OK", other, Some("\"1\"")),
        answer("DELETE", "/cal/b.ics", "204 No Content", "", None),
    ]);
    let (_dir, store, creds, cal) = fake_store(&base);
    lock(&store)
        .record_server_copy(cal, "/cal/b.ics", Some("\"1\""), &event("b@tca"))
        .unwrap();
    let kept = pending::queue_retitle(&lock(&store), &target(cal, "/cal/a.ics"), "Mine").unwrap();
    conflicted(&store, pending::SCHEDULING_REFUSED);
    pending::queue_delete(&mut lock(&store), &target(cal, "/cal/b.ics"), false).unwrap();

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.deferred), (1, 0));
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].id, kept);
}

#[test]
fn a_delete_that_was_not_sent_leaves_the_conflict() {
    let failing = |status: &'static str| vec![answer("GET", "/cal/a.ics", status, "", None)];
    // Not pushed yet; held back by an older change; no answer; login refused.
    let cases = [
        ("unpushed", vec![]),
        ("held back", failing("500 Internal Server Error")),
        ("failed", failing("500 Internal Server Error")),
        ("refused", failing("401 Unauthorized")),
    ];
    for (case, script) in cases {
        let meeting = Meeting::new(&hosted(), script);
        if case == "held back" {
            let place = Changes {
                location: Some("Here".into()),
                ..Changes::default()
            };
            pending::queue_edit(&lock(&meeting.store), &meeting.target(), place).unwrap();
        }
        pending::queue_retitle(&lock(&meeting.store), &meeting.target(), "Mine").unwrap();
        conflicted(&meeting.store, pending::SCHEDULING_REFUSED);
        let delete = pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), false)
            .unwrap()
            .unwrap();
        if case != "unpushed" {
            let pushed = Sync::new().push_pending(&meeting.store, &meeting.creds, now());
            assert_eq!(pushed.is_err(), case == "refused", "{case}");
            meeting.requests();
        }
        pending::discard_change(&mut lock(&meeting.store), delete).unwrap();

        let changes = lock(&meeting.store).pending_changes().unwrap();
        assert_eq!(
            changes.last().unwrap().state,
            ChangeState::Conflict(pending::SCHEDULING_REFUSED.into()),
            "{case}"
        );
    }
}

#[test]
fn a_delete_that_conflicts_itself_keeps_the_earlier_conflict() {
    let meeting = Meeting::new(
        &hosted(),
        vec![answer(
            "GET",
            "/cal/a.ics",
            "200 OK",
            &hosted(),
            Some("\"2\""),
        )],
    );
    pending::queue_retitle(&lock(&meeting.store), &meeting.target(), "Mine").unwrap();
    conflicted(&meeting.store, pending::SCHEDULING_REFUSED);
    pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), false).unwrap();

    assert_eq!(meeting.push().conflicts, 1);
    let states: Vec<ChangeState> = lock(&meeting.store)
        .pending_changes()
        .unwrap()
        .into_iter()
        .map(|change| change.state)
        .collect();
    assert_eq!(
        states,
        [pending::SCHEDULING_REFUSED, pending::DELETE_RACES_EDIT]
            .map(|reason| ChangeState::Conflict(reason.into()))
    );
}

#[test]
fn an_edit_between_a_conflict_and_the_delete_is_never_sent() {
    let meeting = Meeting::new(
        &hosted(),
        vec![
            answer("GET", "/cal/a.ics", "200 OK", &hosted(), Some("\"1\"")),
            answer("DELETE", "/cal/a.ics", "204 No Content", "", None),
        ],
    );
    pending::queue_retitle(&lock(&meeting.store), &meeting.target(), "Mine").unwrap();
    conflicted(&meeting.store, pending::SCHEDULING_REFUSED);
    let place = Changes {
        location: Some("Here".into()),
        ..Changes::default()
    };
    pending::queue_edit(&lock(&meeting.store), &meeting.target(), place).unwrap();
    pending::queue_delete(&mut lock(&meeting.store), &meeting.target(), false).unwrap();
    assert_eq!(lock(&meeting.store).pending_changes().unwrap().len(), 3);

    assert_eq!(meeting.push().pushed, 1);
    meeting.requests();
    meeting.assert_deleted();
}

#[test]
fn a_split_or_a_deleted_occurrence_leaves_the_conflict_to_the_user() {
    let series = || {
        let (base, _requests, extra, guard) = scripted(vec![]);
        let (dir, store, creds, cal) = fake_store(&base);
        lock(&store)
            .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
            .unwrap();
        (
            dir,
            store,
            creds,
            target(cal, "/cal/series.ics"),
            extra,
            guard,
        )
    };

    // A Split may be half done on the server: the delete waits for it.
    let (_dir, store, creds, head, _extra, _guard) = series();
    pending::queue_split(
        &mut lock(&store),
        &head,
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();
    conflicted(&store, pending::SCHEDULING_REFUSED);
    pending::queue_delete(&mut lock(&store), &head, false).unwrap();
    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.deferred), (0, 1));

    // One Occurrence deleted: the Series still shows, with its Conflict.
    let (_dir, store, creds, head, _extra, _guard) = series();
    pending::queue_retitle(&lock(&store), &head, "Mine").unwrap();
    conflicted(&store, pending::SCHEDULING_REFUSED);
    pending::queue_exclude(&lock(&store), &head, "20270126T090000").unwrap();
    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!((report.pushed, report.deferred), (0, 1));
    assert_eq!(lock(&store).pending_changes().unwrap().len(), 2);
}

#[test]
fn a_delete_drops_a_conflict_over_one_occurrence_but_not_one_an_undo_shares() {
    let delete_series = || {
        vec![
            answer("GET", "/cal/series.ics", "200 OK", SERIES, Some("\"1\"")),
            answer("DELETE", "/cal/series.ics", "204 No Content", "", None),
        ]
    };
    for undone in [false, true] {
        let script = if undone { vec![] } else { delete_series() };
        let (base, _requests, _extra, _guard) = scripted(script);
        let (_dir, store, creds, cal) = fake_store(&base);
        let series = target(cal, "/cal/series.ics");
        lock(&store)
            .record_server_copy(cal, &series.href, Some("\"1\""), SERIES.as_bytes())
            .unwrap();
        let first = pending::queue_exclude(&lock(&store), &series, "20270126T090000").unwrap();
        conflicted(&store, pending::SCHEDULING_REFUSED);
        if undone {
            let undo = pending::queue_exclude(&lock(&store), &series, "20270202T090000").unwrap();
            lock(&store).set_reverses(undo, Some(first)).unwrap();
            conflicted(&store, pending::SCHEDULING_REFUSED);
        }
        pending::queue_delete(&mut lock(&store), &series, false).unwrap();

        let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
        let left = lock(&store).pending_changes().unwrap().len();
        if undone {
            // The Undo and the delete both wait behind the first Conflict.
            assert_eq!((report.pushed, report.deferred, left), (0, 2, 3));
        } else {
            assert_eq!((report.pushed, report.deferred, left), (1, 0, 0));
        }
    }
}

/// The Occurrences in `window`, read by the week view's way and by replaying
/// every Event: calendar, resource, title, start and flags of each.
fn assert_range_matches_a_full_read(store: &Store, window: &std::ops::Range<Timestamp>) {
    let row = |calendar: CalendarId, href: &str, one: &tca_core::ical::Occurrence, flags| {
        format!("{calendar:?} {href} {one:?} {flags:?}")
    };
    let mut narrow: Vec<String> = store
        .occurrences(window.clone(), &TimeZone::UTC)
        .unwrap()
        .iter()
        .map(|one| {
            row(
                one.calendar,
                &one.href,
                &one.occurrence,
                (one.pending, one.conflict),
            )
        })
        .collect();
    let mut full: Vec<String> = store
        .local_events()
        .unwrap()
        .iter()
        .flat_map(|local| {
            local
                .event
                .occurrences(window.clone(), &TimeZone::UTC)
                .into_iter()
                .map(|one| {
                    row(
                        local.calendar,
                        &local.href,
                        &one,
                        (local.pending, local.conflict),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    narrow.sort();
    full.sort();
    assert_eq!(narrow, full);
}

#[test]
fn a_range_read_with_changes_queued_shows_what_a_full_read_does() {
    let instant = |text: &str| text.parse::<Timestamp>().unwrap();
    let here = instant("2026-12-14T00:00:00Z")..instant("2026-12-21T00:00:00Z");
    let later = instant("2027-01-04T00:00:00Z")..instant("2027-03-01T00:00:00Z");
    let to_later = || Changes {
        times: Some((
            instant("2027-02-10T09:00:00Z").as_second(),
            instant("2027-02-10T10:00:00Z").as_second(),
        )),
        ..Changes::default()
    };
    let hrefs = |store: &Store, window: &std::ops::Range<Timestamp>| -> Vec<String> {
        let found = store.occurrences(window.clone(), &TimeZone::UTC).unwrap();
        found.into_iter().map(|one| one.href).collect()
    };

    let (_dir, store, _creds, cal) = fake_store("http://127.0.0.1:9/");
    let mut store = lock(&store);
    let other = {
        let account = store.accounts().unwrap()[0].id;
        store.add_calendar(account, "/cal2/", "Other").unwrap()
    };
    for name in ["moved", "deleted", "carried", "failed", "still"] {
        let raw = event(&format!("{name}@tca"));
        store
            .record_server_copy(cal, &format!("/cal/{name}.ics"), Some("\"1\""), &raw)
            .unwrap();
    }
    store
        .record_server_copy(cal, "/cal/series.ics", Some("\"1\""), SERIES.as_bytes())
        .unwrap();
    // Every span is known before anything is queued.
    let before = hrefs(&store, &here);
    assert!(before.contains(&"/cal/moved.ics".to_owned()));

    let at = |href: &str| target(cal, href);
    pending::queue_edit(&store, &at("/cal/moved.ics"), to_later()).unwrap();
    pending::queue_delete(&mut store, &at("/cal/deleted.ics"), false).unwrap();
    pending::queue_create(&mut store, cal, "/cal/new.ics", &event("new@tca")).unwrap();
    let raw = event("carried@tca");
    pending::queue_move(
        &mut store,
        &at("/cal/carried.ics"),
        other,
        "/cal2/carried.ics",
        &raw,
        &raw,
        None,
    )
    .unwrap();
    pending::queue_split(
        &mut store,
        &at("/cal/series.ics"),
        "20270126T090000",
        "tail@tca",
        "/cal/tail.ics",
        None,
    )
    .unwrap();
    let conflict = pending::queue_retitle(&store, &at("/cal/still.ics"), "Mine").unwrap();
    store
        .mark_conflict(conflict, pending::SCHEDULING_REFUSED)
        .unwrap();
    let reverted = pending::queue_edit(&store, &at("/cal/failed.ics"), to_later()).unwrap();
    store.mark_reverted(reverted).unwrap();

    assert_range_matches_a_full_read(&store, &here);
    assert_range_matches_a_full_read(&store, &later);
    // Moved out of one week and into the other; the reverted one stays.
    let (now_here, now_later) = (hrefs(&store, &here), hrefs(&store, &later));
    assert!(!now_here.contains(&"/cal/moved.ics".to_owned()));
    assert!(now_later.contains(&"/cal/moved.ics".to_owned()));
    assert!(now_here.contains(&"/cal/failed.ics".to_owned()));
    // The rows a Split and a Move write beside their own, which both reads
    // above would miss alike.
    let pending = |window: &std::ops::Range<Timestamp>, calendar, href: &str| {
        let found = store.occurrences(window.clone(), &TimeZone::UTC).unwrap();
        found
            .iter()
            .find(|one| one.calendar == calendar && one.href == href)
            .map(|one| one.pending)
    };
    assert_eq!(pending(&later, cal, "/cal/tail.ics"), Some(true));
    assert_eq!(pending(&here, other, "/cal2/carried.ics"), Some(true));

    // The list still names every change, by the title the user sees.
    let listed = contract::list_pending_changes(&store).unwrap();
    assert_eq!(listed.len(), store.pending_changes().unwrap().len());
    assert!(listed.iter().all(|one| one.title.is_some()));
    let kept = listed
        .iter()
        .find(|one| one.change_id == conflict.raw())
        .unwrap();
    assert_eq!(kept.title.as_deref(), Some("Mine"));
}
