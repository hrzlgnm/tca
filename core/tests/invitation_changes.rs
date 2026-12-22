// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! An organizer's change to an Invitation's time or place (issue #567):
//! what the popover, the card and the desktop notification say about it.

use jiff::Timestamp;
use tca_core::{
    contract::{self, Moment, OccurrenceId, RangeQuery},
    invitation_changes::{
        ChangedPart, InvitationChange, InvitationNotice, dismiss_invitation_changes,
        take_invitation_notices,
    },
    store::{CalendarId, NewAccount, Store},
};

const HREF: &str = "/dav/calendars/me/work/invite.ics";
const ZONE: &str = "Europe/Berlin";

/// A one-off Invitation, Dec 16, 15:00–16:00 in Berlin, in Room 1.
const INVITE: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:invite@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=America/New_York:20261216T090000\r\n\
DTEND;TZID=America/New_York:20261216T100000\r\n\
SUMMARY:Planning\r\n\
LOCATION:Room 1\r\n\
ORGANIZER;CN=Chair:mailto:chair@example.org\r\n\
ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:other@example.org\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

/// The people of every component of a Series.
const PEOPLE: &str = "ORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\n";

struct Fixture {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    store: Store,
    cal: CalendarId,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tca.db");
    let store = Store::open(&path).unwrap();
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
        path,
        store,
        cal,
    }
}

impl Fixture {
    fn sync(&mut self, raw: &str) {
        self.store
            .record_server_copy_keeping_delete(self.cal, HREF, None, raw.as_bytes(), None)
            .unwrap();
    }

    fn id(&self, recurrence_id: Option<&str>) -> OccurrenceId {
        OccurrenceId {
            calendar_id: self.cal.raw(),
            uid: "invite@tca".into(),
            recurrence_id: recurrence_id.map(Into::into),
        }
    }

    fn changes(&self, recurrence_id: Option<&str>) -> Vec<InvitationChange> {
        contract::get_occurrence(&self.store, &self.id(recurrence_id), ZONE)
            .unwrap()
            .invitation_changes
    }

    fn notices(&self) -> Vec<InvitationNotice> {
        let now: Timestamp = "2026-12-10T00:00:00Z".parse().unwrap();
        take_invitation_notices(&self.store, ZONE, now).unwrap()
    }

    /// The identities of the Occurrences marked on their cards.
    fn marked(&self) -> Vec<Option<String>> {
        let query = RangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2027-01-10".into(),
            display_zone: ZONE.into(),
            calendar_ids: vec![self.cal.raw()],
            include_time_entries: false,
        };
        contract::get_range(&self.store, &query)
            .unwrap()
            .occurrences
            .into_iter()
            .filter(|one| one.changed)
            .map(|one| one.id.recurrence_id)
            .collect()
    }
}

/// `start/end` as written on the Display zone's clock, or as dates.
fn span(start: &Moment, end: &Moment) -> String {
    let text = |moment: &Moment| match moment {
        Moment::Timed(at) => at.local.clone(),
        Moment::Date(day) => day.clone(),
    };
    format!("{}/{}", text(start), text(end))
}

fn time(change: &InvitationChange) -> Option<(String, String)> {
    let change = change.time.as_ref()?;
    Some((
        span(&change.from.start, &change.from.end),
        span(&change.to.start, &change.to.end),
    ))
}

fn place(change: &InvitationChange) -> Option<(Option<&str>, Option<&str>)> {
    let change = change.location.as_ref()?;
    Some((change.from.as_deref(), change.to.as_deref()))
}

fn pair(from: &str, to: &str) -> Option<(String, String)> {
    Some((from.into(), to.into()))
}

fn series(body: &str, overrides: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
         BEGIN:VEVENT\r\nUID:invite@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         SUMMARY:Weekly\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\n{body}{PEOPLE}END:VEVENT\r\n\
         {overrides}END:VCALENDAR\r\n"
    )
}

fn over(identity: &str, body: &str) -> String {
    format!(
        "BEGIN:VEVENT\r\nUID:invite@tca\r\nDTSTAMP:20261201T000000Z\r\nSUMMARY:Weekly\r\n\
         RECURRENCE-ID:{identity}\r\n{body}{PEOPLE}END:VEVENT\r\n"
    )
}

const AT_TEN: &str = "DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\nLOCATION:Room 1\r\n";

#[test]
fn a_moved_invitation_tells_old_and_new_once_and_stays_marked() {
    let mut f = fixture();
    f.sync(INVITE);
    assert_eq!(f.notices(), [], "the first sync says nothing");
    assert_eq!(f.marked(), []);

    let moved = INVITE
        .replace("20261216T090000", "20261223T110000")
        .replace("20261216T100000", "20261223T120000")
        .replace("Room 1", "Room 2");
    f.sync(&moved);
    f.sync(&moved);
    let shown = f.changes(None);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].part, ChangedPart::Event);
    assert_eq!(
        time(&shown[0]),
        pair(
            "2026-12-16T15:00:00/2026-12-16T16:00:00",
            "2026-12-23T17:00:00/2026-12-23T18:00:00"
        )
    );
    assert_eq!(place(&shown[0]), Some((Some("Room 1"), Some("Room 2"))));
    let notices = f.notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id, f.id(None));
    assert_eq!(notices[0].title, "Planning");
    assert_eq!(
        notices[0].body,
        "New time: Wed 23 Dec 2026, 17:00–18:00 (was Wed 16 Dec 2026, 15:00–16:00)\n\
         New place: Room 2 (was Room 1)"
    );
    assert_eq!(f.notices(), [], "told once");

    // It outlives a restart.
    f.store = Store::open(&f.path).unwrap();
    assert_eq!(f.notices(), []);
    assert_eq!(f.marked(), [None]);
    assert_eq!(f.changes(None), shown);

    dismiss_invitation_changes(&f.store, &f.id(None), &shown, ZONE).unwrap();
    assert_eq!(f.marked(), []);
    assert_eq!(f.changes(None), []);
}

#[test]
fn changes_to_anything_else_say_nothing() {
    let mut f = fixture();
    f.sync(INVITE);
    for same in [
        INVITE.replace("Planning", "Planning II"),
        INVITE.replace("LOCATION:Room 1", "LOCATION:Room 1\r\nDESCRIPTION:Agenda"),
        INVITE.replace("NEEDS-ACTION:mailto:other", "ACCEPTED:mailto:other"),
        INVITE.replace("NEEDS-ACTION:mailto:me", "ACCEPTED:mailto:me"),
        // The server rewrites the same instants in UTC, with a DURATION.
        INVITE
            .replace(
                "DTSTART;TZID=America/New_York:20261216T090000",
                "DTSTART:20261216T140000Z",
            )
            .replace(
                "DTEND;TZID=America/New_York:20261216T100000",
                "DURATION:PT1H",
            ),
    ] {
        f.sync(&same);
        assert_eq!(f.notices(), [], "{same}");
        assert_eq!(f.marked(), [], "{same}");
    }
}

#[test]
fn a_meeting_the_user_organizes_never_counts() {
    let mut f = fixture();
    let mine = INVITE.replace("chair@example.org", "me@example.org");
    f.sync(&mine);
    f.sync(&mine.replace("Room 1", "Room 2"));
    assert_eq!(f.notices(), []);
    assert_eq!(f.marked(), []);
}

#[test]
fn unseen_changes_add_up_and_a_change_taken_back_clears_the_mark() {
    let mut f = fixture();
    f.sync(INVITE);
    f.sync(&INVITE.replace("Room 1", "Room 2"));
    let first = f.changes(None);
    f.notices();
    f.sync(&INVITE.replace("Room 1", "Room 3"));
    assert_eq!(
        place(&f.changes(None)[0]),
        Some((Some("Room 1"), Some("Room 3")))
    );
    assert_eq!(f.notices()[0].body, "New place: Room 3 (was Room 2)");

    // Dismissing what was shown before the newer change keeps the newer one.
    dismiss_invitation_changes(&f.store, &f.id(None), &first, ZONE).unwrap();
    assert_eq!(f.marked(), [None]);

    f.sync(INVITE);
    assert_eq!(f.marked(), []);
    assert_eq!(f.notices()[0].body, "New place: Room 1 (was Room 3)");
}

#[test]
fn a_removed_place_says_so() {
    let mut f = fixture();
    f.sync(INVITE);
    f.sync(&INVITE.replace("LOCATION:Room 1\r\n", ""));
    assert_eq!(place(&f.changes(None)[0]), Some((Some("Room 1"), None)));
}

#[test]
fn a_moved_series_names_the_series_and_marks_every_occurrence() {
    let mut f = fixture();
    f.sync(&series(AT_TEN, ""));
    f.sync(&series(
        &AT_TEN
            .replace("T100000", "T120000")
            .replace("T110000", "T130000"),
        "",
    ));
    assert_eq!(f.marked().len(), 4);
    let changes = f.changes(Some("20261222T120000Z"));
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].part, ChangedPart::Series);
    assert_eq!(
        time(&changes[0]),
        pair(
            "2026-12-15T11:00:00/2026-12-15T12:00:00",
            "2026-12-15T13:00:00/2026-12-15T14:00:00"
        )
    );
    assert_eq!(place(&changes[0]), None);
    let notices = f.notices();
    assert!(notices[0].body.starts_with("Series: New time: "));
    assert_eq!(
        notices[0].id,
        f.id(Some("20261215T120000Z")),
        "opens its next Occurrence"
    );
}

#[test]
fn one_moved_occurrence_names_and_marks_only_itself() {
    let mut f = fixture();
    f.sync(&series(AT_TEN, ""));
    let moved = over(
        "20261222T100000Z",
        "DTSTART:20261223T100000Z\r\nDTEND:20261223T110000Z\r\nLOCATION:Room 1\r\n",
    );
    f.sync(&series(AT_TEN, &moved));
    let identity = "20261222T100000Z";
    assert_eq!(f.marked(), [Some(identity.to_owned())]);
    let changes = f.changes(Some(identity));
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].part, ChangedPart::Occurrence);
    assert_eq!(
        time(&changes[0]),
        pair(
            "2026-12-22T11:00:00/2026-12-22T12:00:00",
            "2026-12-23T11:00:00/2026-12-23T12:00:00"
        )
    );
    assert_eq!(place(&changes[0]), None);
    assert_eq!(f.changes(Some("20261215T100000Z")), []);
    assert_eq!(f.notices()[0].id, f.id(Some(identity)));

    // Back on the Series' rule.
    f.sync(&series(AT_TEN, ""));
    assert_eq!(f.marked(), []);
}

#[test]
fn an_occurrence_only_renamed_or_following_its_series_is_not_named() {
    let mut f = fixture();
    let renamed = over("20261222T100000Z", &AT_TEN.replace("20261215", "20261222"))
        .replace("SUMMARY:Weekly", "SUMMARY:Special");
    f.sync(&series(AT_TEN, ""));
    f.sync(&series(AT_TEN, &renamed));
    assert_eq!(f.marked(), []);

    f.sync(&series(AT_TEN, &renamed).replace("Room 1", "Room 2"));
    let changes = f.changes(Some("20261222T100000Z"));
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].part, ChangedPart::Series);
}

#[test]
fn an_invitation_to_one_occurrence_names_that_occurrence() {
    let mut f = fixture();
    let alone = |body: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{}END:VCALENDAR\r\n",
            over("20261222T100000Z", body)
        )
    };
    let body = AT_TEN.replace("20261215", "20261222");
    f.sync(&alone(&body));
    f.sync(&alone(&body.replace("Room 1", "Room 2")));
    let notices = f.notices();
    assert_eq!(notices.len(), 1);
    let detail = contract::get_occurrence(&f.store, &notices[0].id, ZONE).unwrap();
    let change = &detail.invitation_changes[0];
    assert_eq!(place(change), Some((Some("Room 1"), Some("Room 2"))));
    assert_eq!(change.part, ChangedPart::Occurrence);
}

#[test]
fn an_all_day_invitation_tells_its_dates() {
    let mut f = fixture();
    let day = |from: &str, to: &str| {
        INVITE
            .replace(
                "DTSTART;TZID=America/New_York:20261216T090000",
                &format!("DTSTART;VALUE=DATE:{from}"),
            )
            .replace(
                "DTEND;TZID=America/New_York:20261216T100000",
                &format!("DTEND;VALUE=DATE:{to}"),
            )
    };
    f.sync(&day("20261216", "20261217"));
    f.sync(&day("20261217", "20261219"));
    assert_eq!(
        time(&f.changes(None)[0]),
        pair("2026-12-16/2026-12-17", "2026-12-17/2026-12-19")
    );
    assert_eq!(
        f.notices()[0].body,
        "New time: Thu 17 Dec 2026 – Fri 18 Dec 2026 (was Wed 16 Dec 2026)"
    );
}

/// Floating times lie where the Display zone puts them: whether one written
/// in a zone since has moved is told there, the same by card and popover.
#[test]
fn a_floating_time_given_a_zone_moved_only_if_it_did_for_the_user() {
    let floating = INVITE
        .replace(
            "DTSTART;TZID=America/New_York:20261216T090000",
            "DTSTART:20261216T150000",
        )
        .replace(
            "DTEND;TZID=America/New_York:20261216T100000",
            "DTEND:20261216T160000",
        );
    let mut f = fixture();
    f.sync(&floating);
    f.sync(INVITE);
    assert_eq!(f.marked(), [], "15:00 in Berlin either way");
    assert_eq!(f.changes(None), []);
    assert_eq!(f.notices(), []);

    let mut f = fixture();
    f.sync(&floating);
    f.sync(
        &floating
            .replace("T150000", "T150000Z")
            .replace("T160000", "T160000Z"),
    );
    assert_eq!(f.marked(), [None], "16:00 in Berlin now");
    assert_eq!(f.changes(None).len(), 1);
    assert_eq!(f.notices().len(), 1);
}

/// An Occurrence is named by its day in the Display zone, not by the
/// Series' own clock, and two on one day stay apart.
#[test]
fn occurrences_are_named_by_the_users_day_and_told_apart() {
    let mut f = fixture();
    let late = "DTSTART;TZID=America/New_York:20261215T200000\r\n\
DTEND;TZID=America/New_York:20261215T210000\r\n";
    let rule = |raw: String| raw.replace("FREQ=WEEKLY", "FREQ=WEEKLY;BYHOUR=20,22");
    let moved = |hour: &str| {
        over(
            &format!("20261222T{hour}0000"),
            &format!(
                "DTSTART;TZID=America/New_York:20261222T{hour}3000\r\n\
DTEND;TZID=America/New_York:20261222T{hour}4500\r\n"
            ),
        )
        .replace("RECURRENCE-ID:", "RECURRENCE-ID;TZID=America/New_York:")
    };
    f.sync(&rule(series(late, "")));
    f.sync(&rule(series(late, &(moved("20") + &moved("22")))));
    let changes = f.changes(Some("20261222T200000"));
    assert_eq!(changes.len(), 2);
    assert_ne!(changes[0].recurrence_id, changes[1].recurrence_id);
    assert_eq!(
        span(&changes[0].before.start, &changes[0].before.end),
        "2026-12-23T02:00:00/2026-12-23T03:00:00"
    );
    assert!(
        f.notices()[0]
            .body
            .starts_with("Occurrence of Wed 23 Dec 2026: New time: ")
    );
}
