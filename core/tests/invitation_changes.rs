// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! An organizer's change to an Invitation's time or place (issue #567):
//! what the popover, the card and the desktop notification say about it.

use jiff::Timestamp;
use tca_core::{
    contract::{self, CalendarRangeQuery, Moment, OccurrenceId},
    invitation_changes::{
        ChangedPart, InvitationChange, InvitationNotice, dismiss_invitation_changes,
        take_invitation_notices,
    },
    store::{CalendarId, NewAccount, Store, SyncState},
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
        let query = CalendarRangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2027-01-10".into(),
            display_zone: ZONE.into(),
            calendar_ids: vec![self.cal.raw()],
        };
        contract::get_calendar_range(&self.store, &query)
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
    assert_eq!(notices[0].title.as_deref(), Some("Planning"));
    assert_eq!(
        time(&notices[0].changes[0]),
        pair(
            "2026-12-16T15:00:00/2026-12-16T16:00:00",
            "2026-12-23T17:00:00/2026-12-23T18:00:00"
        )
    );
    assert_eq!(
        place(&notices[0].changes[0]),
        Some((Some("Room 1"), Some("Room 2")))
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
    assert_eq!(
        place(&f.notices()[0].changes[0]),
        Some((Some("Room 2"), Some("Room 3")))
    );

    // Dismissing what was shown before the newer change keeps the newer one.
    dismiss_invitation_changes(&f.store, &f.id(None), &first, ZONE).unwrap();
    assert_eq!(f.marked(), [None]);

    f.sync(INVITE);
    assert_eq!(f.marked(), []);
    assert_eq!(
        place(&f.notices()[0].changes[0]),
        Some((Some("Room 3"), Some("Room 1")))
    );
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
    assert_eq!(notices[0].changes, changes);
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
        time(&f.notices()[0].changes[0]),
        pair("2026-12-16/2026-12-17", "2026-12-17/2026-12-19")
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
    assert_eq!(f.notices()[0].changes, changes);
}

fn repeat(change: &InvitationChange) -> Option<(String, String)> {
    let change = change.repeat.as_ref()?;
    pair(&change.from.to_string(), &change.to.to_string())
}

/// A Series of `rule`, Tue 15 Dec 2026, 10:00–11:00 in `zone`.
fn ruled(rule: &str, zone: &str) -> String {
    series(
        &format!(
            "DTSTART;TZID={zone}:20261215T100000\r\nDTEND;TZID={zone}:20261215T110000\r\n\
             LOCATION:Room 1\r\n"
        ),
        "",
    )
    .replace("RRULE:FREQ=WEEKLY;COUNT=4", &format!("RRULE:{rule}"))
}

const NY: &str = "America/New_York";

#[test]
fn a_changed_repeat_is_told_for_the_whole_series() {
    let mut f = fixture();
    f.sync(&ruled("FREQ=WEEKLY;BYDAY=TU,TH", NY));
    f.sync(&ruled("FREQ=WEEKLY;BYDAY=TU,FR", NY));
    let id = Some("20261215T100000");
    let changes = f.changes(id);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].part, ChangedPart::Series);
    assert_eq!(time(&changes[0]), None);
    assert_eq!(
        repeat(&changes[0]),
        pair("Weekly on Tue, Thu", "Weekly on Tue, Fri")
    );
    assert!(f.marked().len() > 4, "every Occurrence");
    let notices = f.notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(
        repeat(&notices[0].changes[0]),
        pair("Weekly on Tue, Thu", "Weekly on Tue, Fri")
    );
    dismiss_invitation_changes(&f.store, &f.id(id), &changes, ZONE).unwrap();
    assert_eq!(f.marked(), []);
}

#[test]
fn an_event_that_starts_or_stops_repeating_says_so() {
    let once = ruled("X", NY).replace("RRULE:X\r\n", "");
    let weekly = ruled("FREQ=WEEKLY", NY);
    let mut f = fixture();
    f.sync(&once);
    f.sync(&weekly);
    assert_eq!(
        repeat(&f.changes(Some("20261222T100000"))[0]),
        pair("Does not repeat", "Weekly on Tue")
    );
    let mut f = fixture();
    f.sync(&weekly);
    f.sync(&once);
    assert_eq!(
        repeat(&f.changes(None)[0]),
        pair("Weekly on Tue", "Does not repeat")
    );
}

#[test]
fn a_first_time_and_a_repeat_changed_together_are_both_told() {
    let mut f = fixture();
    f.sync(&ruled("FREQ=WEEKLY", NY));
    f.sync(&ruled("FREQ=WEEKLY;INTERVAL=2", NY).replace("15T1", "15T2"));
    let changes = f.changes(Some("20261215T200000"));
    assert_eq!(changes.len(), 1);
    assert!(changes[0].time.is_some());
    assert_eq!(
        repeat(&changes[0]),
        pair("Weekly on Tue", "Every 2 weeks on Tue")
    );
}

#[test]
fn ends_single_dates_and_other_spellings_of_a_rule_say_nothing() {
    for (was, now) in [
        ("FREQ=WEEKLY;COUNT=10", "FREQ=WEEKLY;UNTIL=20270105T150000Z"),
        ("FREQ=WEEKLY", "FREQ=WEEKLY;INTERVAL=1;BYDAY=TU;WKST=SU"),
        ("FREQ=WEEKLY;BYDAY=TU,TH", "BYDAY=TH,TU;FREQ=WEEKLY"),
        // Too dense to follow, so only its wording can tell.
        (
            "FREQ=MINUTELY;COUNT=3;BYMINUTE=0,30;BYHOUR=10,11",
            "FREQ=MINUTELY;COUNT=3;BYMINUTE=30,0,0;BYHOUR=11,10",
        ),
        ("FREQ=MONTHLY", "FREQ=MONTHLY;BYMONTHDAY=15"),
        ("FREQ=MONTHLY;BYDAY=3TU", "FREQ=MONTHLY;BYDAY=TU;BYSETPOS=3"),
        ("FREQ=YEARLY", "FREQ=YEARLY;BYMONTH=12;BYMONTHDAY=15"),
        (
            "FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR",
            "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR;BYHOUR=10",
        ),
        (
            "FREQ=WEEKLY",
            "FREQ=WEEKLY\r\nEXDATE;TZID=America/New_York:20261222T100000\r\n\
             RDATE;TZID=America/New_York:20261224T100000",
        ),
    ] {
        let mut f = fixture();
        f.sync(&ruled(was, NY));
        f.sync(&ruled(now, NY));
        assert_eq!(f.notices(), [], "{was} -> {now}");
        assert_eq!(f.marked(), [], "{was} -> {now}");
    }
}

/// Weeks of a Series written out one by one are the rule they follow.
#[test]
fn a_rule_and_the_dates_it_leads_to_are_the_same_repeat() {
    let weekly = |more: &str| ruled(&format!("FREQ=WEEKLY{more}"), NY);
    let dates = |list: &str| {
        ruled("X", NY).replace(
            "RRULE:X",
            &format!(
                "RDATE;TZID=America/New_York:{}",
                list.replace(',', "T100000,") + "T100000"
            ),
        )
    };
    let same = dates("20261222,20261229,20270105");
    let called_off = "\r\nEXDATE;TZID=America/New_York:20261222T100000";
    for (was, now) in [
        (weekly(";COUNT=4"), same.clone()),
        (same.clone(), weekly(";COUNT=4")),
        (weekly(""), same.clone()),
        (weekly(called_off), dates("20261229,20270105")),
        // Dates added to a one-off Event.
        (ruled("X", NY).replace("RRULE:X\r\n", ""), same.clone()),
    ] {
        let mut f = fixture();
        f.sync(&was);
        f.sync(&now);
        assert_eq!(f.notices(), [], "{was}\n{now}");
        assert_eq!(f.marked(), [], "{was}\n{now}");
    }

    let other = dates("20261223,20261230,20270106");
    let mut f = fixture();
    f.sync(&weekly(""));
    f.sync(&other);
    assert_eq!(
        repeat(&f.notices()[0].changes[0]),
        pair("Weekly on Tue", "No repeat rule")
    );
    let mut f = fixture();
    f.sync(&other);
    f.sync(&weekly(""));
    assert_eq!(
        repeat(&f.notices()[0].changes[0]),
        pair("No repeat rule", "Weekly on Tue")
    );
}

#[test]
fn a_changed_zone_is_told_only_if_it_shifts_an_upcoming_occurrence() {
    let berlin = |rule: &str| {
        ruled(rule, "Europe/Berlin")
            .replace("20261215T100000", "20261215T160000")
            .replace("20261215T110000", "20261215T170000")
    };
    // The two zones change to summer time weeks apart.
    let mut f = fixture();
    f.sync(&ruled("FREQ=WEEKLY", NY));
    f.sync(&berlin("FREQ=WEEKLY"));
    let changes = f.changes(Some("20261215T160000"));
    assert_eq!(changes.len(), 1);
    assert_eq!(time(&changes[0]), None, "the first one stays");
    assert_eq!(
        repeat(&changes[0]),
        pair("Weekly on Tue, New York time", "Weekly on Tue, Berlin time")
    );

    // It ends before they part.
    let mut f = fixture();
    f.sync(&ruled("FREQ=WEEKLY;COUNT=4", NY));
    f.sync(&berlin("FREQ=WEEKLY;COUNT=4"));
    assert_eq!(f.marked(), []);

    // They parted in March, and it ends before they do again.
    let mut f = fixture();
    let past = |raw: String| {
        raw.replace(
            "DTSTART;TZID=America/New_York:20261215",
            "DTSTART;TZID=America/New_York:20260113",
        )
        .replace(
            "DTEND;TZID=America/New_York:20261215",
            "DTEND;TZID=America/New_York:20260113",
        )
        .replace(
            "DTSTART;TZID=Europe/Berlin:20261215",
            "DTSTART;TZID=Europe/Berlin:20260113",
        )
        .replace(
            "DTEND;TZID=Europe/Berlin:20261215",
            "DTEND;TZID=Europe/Berlin:20260113",
        )
    };
    f.sync(&past(ruled("FREQ=WEEKLY;COUNT=50", NY)));
    f.sync(&past(berlin("FREQ=WEEKLY;COUNT=50")));
    assert_eq!(f.marked(), []);

    // Another name for the same clock.
    let mut f = fixture();
    f.sync(&ruled("FREQ=WEEKLY", NY));
    f.sync(&ruled("FREQ=WEEKLY", "US/Eastern"));
    assert_eq!(f.marked(), []);
    assert_eq!(f.notices(), []);
}

/// Tokyo has no summer time: Tuesday 08:00 there is Monday 23:00 UTC.
#[test]
fn a_rule_rewritten_on_another_clock_says_nothing() {
    let mut f = fixture();
    f.sync(
        &ruled("FREQ=WEEKLY;BYDAY=TU", "Asia/Tokyo")
            .replace("T100000", "T080000")
            .replace("T110000", "T090000"),
    );
    f.sync(
        &series(
            "DTSTART:20261214T230000Z\r\nDTEND:20261215T000000Z\r\nLOCATION:Room 1\r\n",
            "",
        )
        .replace(";COUNT=4", ";BYDAY=MO"),
    );
    assert_eq!(f.marked(), []);
    assert_eq!(f.notices(), []);
}

const TAIL_HREF: &str = "/dav/calendars/me/work/tail.ics";

/// A Calendar already synced, with the old Series in it.
fn with_old_series() -> Fixture {
    let mut f = fixture();
    f.sync(&ruled("FREQ=WEEKLY", NY));
    f.end_sync();
    f
}

/// The new Series a "this and following" at Tue 5 Jan leaves, linked as
/// Nextcloud does.
fn tail() -> String {
    ruled("FREQ=WEEKLY", NY)
        .replace("20261215T", "20270105T")
        .replace(
            "UID:invite@tca",
            "UID:tail@tca\r\nRELATED-TO;RELTYPE=SIBLING:invite@tca",
        )
}

fn head() -> String {
    ruled("FREQ=WEEKLY;UNTIL=20270105T145959Z", NY).replace(
        "UID:invite@tca",
        "UID:invite@tca\r\nRELATED-TO;RELTYPE=SIBLING:tail@tca",
    )
}

impl Fixture {
    fn end_sync(&self) {
        let state = SyncState {
            sync_token: Some("t".into()),
            ..SyncState::default()
        };
        self.store.set_sync_state(self.cal, &state).unwrap();
        self.store.begin_pull(self.cal);
    }

    fn sync_tail(&mut self, raw: &str) {
        self.store
            .record_server_copy_keeping_delete(self.cal, TAIL_HREF, None, raw.as_bytes(), None)
            .unwrap();
    }

    fn tail_changes(&self, recurrence_id: &str) -> Vec<InvitationChange> {
        let id = OccurrenceId {
            uid: "tail@tca".into(),
            ..self.id(Some(recurrence_id))
        };
        contract::get_occurrence(&self.store, &id, ZONE)
            .unwrap()
            .invitation_changes
    }
}

#[test]
fn a_moved_split_off_series_is_told_whichever_half_arrives_first() {
    let later = tail()
        .replace("T100000", "T120000")
        .replace("T110000", "T130000")
        .replace("Room 1", "Room 2");
    for head_first in [true, false] {
        let mut f = with_old_series();
        if head_first {
            f.sync(&head());
            f.sync_tail(&later);
        } else {
            f.sync_tail(&later);
            f.sync(&head());
        }
        f.end_sync();
        let notices = f.notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].id.uid, "tail@tca");
        assert_eq!(
            notices[0].id.recurrence_id.as_deref(),
            Some("20270105T120000")
        );
        assert_eq!(
            time(&notices[0].changes[0]),
            pair(
                "2027-01-05T16:00:00/2027-01-05T17:00:00",
                "2027-01-05T18:00:00/2027-01-05T19:00:00"
            )
        );
        assert_eq!(
            place(&notices[0].changes[0]),
            Some((Some("Room 1"), Some("Room 2")))
        );
        // Only the new Series: 5 Jan is the one Tuesday of it in view.
        assert_eq!(f.marked(), [Some("20270105T120000".to_owned())]);
        let changes = f.tail_changes("20270112T120000");
        assert_eq!(changes.len(), 1);
        assert_eq!(repeat(&changes[0]), None);

        f.sync_tail(&later.replace("SUMMARY:Weekly", "SUMMARY:Renamed"));
        assert_eq!(f.notices(), []);
        assert_eq!(f.tail_changes("20270112T120000"), changes, "still waits");
        let id = OccurrenceId {
            uid: "tail@tca".into(),
            ..f.id(Some("20270112T120000"))
        };
        dismiss_invitation_changes(&f.store, &id, &changes, ZONE).unwrap();
        assert_eq!(f.marked(), []);
        f.sync_tail(&later);
        assert_eq!(f.marked(), []);
    }
}

#[test]
fn a_split_onto_another_weekday_tells_the_repeat() {
    let mut f = with_old_series();
    f.sync(&head());
    f.sync_tail(&tail().replace("20270105T", "20270106T"));
    let changes = f.tail_changes("20270106T100000");
    assert_eq!(
        time(&changes[0]),
        pair(
            "2027-01-05T16:00:00/2027-01-05T17:00:00",
            "2027-01-06T16:00:00/2027-01-06T17:00:00"
        )
    );
    assert_eq!(repeat(&changes[0]), pair("Weekly on Tue", "Weekly on Wed"));
}

/// New York's summer time began since the old Series' first Occurrence.
#[test]
fn a_split_across_a_summer_time_change_says_nothing() {
    let mut f = with_old_series();
    f.sync_tail(&tail().replace("20270105T", "20270316T"));
    assert_eq!(f.notices(), []);
    assert_eq!(f.tail_changes("20270316T100000"), []);
}

#[test]
fn splits_that_move_nothing_or_link_to_nothing_known_say_nothing() {
    let moved = tail().replace("Room 1", "Room 2");
    let link = "RELATED-TO;RELTYPE=SIBLING:invite@tca\r\n";
    for quiet in [
        tail(),
        tail().replace("SUMMARY:Weekly", "SUMMARY:Renamed"),
        moved.replace(link, ""),
        moved.replace("SIBLING", "PARENT"),
        moved.replace(":invite@tca", ":unknown@tca"),
        moved.replace("chair@example.org", "someone@example.org"),
    ] {
        let mut f = with_old_series();
        f.sync_tail(&quiet);
        assert_eq!(f.notices(), [], "{quiet}");
        assert_eq!(f.marked(), [], "{quiet}");
    }
}

#[test]
fn halves_that_arrive_in_one_sync_are_both_new() {
    let moved = tail().replace("Room 1", "Room 2");
    // The Calendar's first sync, then one of a Calendar synced before.
    for synced in [false, true] {
        let mut f = fixture();
        if synced {
            f.end_sync();
        }
        f.sync(&head());
        f.sync_tail(&moved);
        assert_eq!(f.notices(), [], "synced before: {synced}");
        assert_eq!(f.marked(), [], "synced before: {synced}");
    }
}

/// The old Series' own undismissed change is what the user has not seen.
#[test]
fn a_split_is_compared_with_what_the_user_last_saw() {
    let mut f = with_old_series();
    f.sync(&ruled("FREQ=WEEKLY", NY).replace("Room 1", "Room 2"));
    f.end_sync();
    f.sync_tail(&tail().replace("Room 1", "Room 3"));
    assert_eq!(
        place(&f.tail_changes("20270105T100000")[0]),
        Some((Some("Room 1"), Some("Room 3")))
    );
}

/// Split twice, the last Series is linked to both before it.
#[test]
fn a_series_split_again_is_compared_with_the_nearest_one() {
    let mut f = with_old_series();
    f.sync_tail(&tail().replace("Room 1", "Room 2"));
    f.end_sync();
    f.notices();
    let third = tail()
        .replace("20270105T", "20270202T")
        .replace("Room 1", "Room 3")
        .replace(
            "UID:tail@tca",
            "UID:third@tca\r\nRELATED-TO;RELTYPE=SIBLING:tail@tca",
        );
    f.store
        .record_server_copy(
            f.cal,
            "/dav/calendars/me/work/third.ics",
            None,
            third.as_bytes(),
        )
        .unwrap();
    assert_eq!(
        place(&f.notices()[0].changes[0]),
        Some((Some("Room 2"), Some("Room 3")))
    );
}

/// Moved by more than half a period, it is still compared with the
/// Occurrence it replaces, whichever half arrives first.
#[test]
fn a_split_moved_far_is_compared_with_the_occurrence_it_replaces() {
    let daily = |raw: String| raw.replace("FREQ=WEEKLY", "FREQ=DAILY");
    let friday = tail().replace("20270105T", "20270108T");
    let monday = tail().replace("20270105T", "20270104T");
    let evening = daily(tail())
        .replace("05T10", "05T23")
        .replace("05T11", "05T23");
    for (old, head, tail, was) in [
        (
            ruled("FREQ=WEEKLY", NY),
            head(),
            friday,
            "2027-01-05T16:00:00",
        ),
        (
            ruled("FREQ=WEEKLY", NY),
            head(),
            monday,
            "2027-01-05T16:00:00",
        ),
        (
            daily(ruled("FREQ=WEEKLY", NY)),
            daily(head()),
            evening,
            "2027-01-05T16:00:00",
        ),
    ] {
        for head_first in [true, false] {
            let mut f = fixture();
            f.sync(&old);
            f.end_sync();
            if head_first {
                f.sync(&head);
            }
            f.sync_tail(&tail);
            let start = tail.split_once("New_York:2027").unwrap().1;
            let changes = f.tail_changes(&format!("2027{}", &start[..11]));
            let change = changes[0].time.as_ref().unwrap();
            let Moment::Timed(from) = &change.from.start else {
                panic!("a timed start");
            };
            assert_eq!(from.local, was, "head first: {head_first}\n{tail}");
        }
    }
}

/// The old Series links to the new one: what it still has was not moved,
/// even where the new one starts among it, or right at one of it.
#[test]
fn a_split_moved_before_kept_occurrences_is_compared_with_the_first_cut_one() {
    for day in ["20261223", "20261229"] {
        let mut f = with_old_series();
        f.sync(&head());
        f.sync_tail(&tail().replace("20270105", day));
        let changes = f.tail_changes(&format!("{day}T100000"));
        assert_eq!(
            time(&changes[0]).unwrap().0,
            "2027-01-05T16:00:00/2027-01-05T17:00:00",
            "{day}"
        );
    }
}

/// A week later at the same time is a move, unless the week between was
/// called off before: where the old Series ends tells the two apart.
#[test]
fn a_split_a_whole_week_later_moved_only_if_it_was_cut_earlier() {
    let later = tail().replace("20270105T", "20270112T");
    let mut f = with_old_series();
    f.sync(&head());
    f.sync_tail(&later);
    assert_eq!(
        time(&f.tail_changes("20270112T100000")[0]).unwrap().0,
        "2027-01-05T16:00:00/2027-01-05T17:00:00"
    );

    let called_off = |raw: String| {
        raw.replace(
            "LOCATION:Room 1",
            "EXDATE;TZID=America/New_York:20270105T100000\r\nLOCATION:Room 1",
        )
    };
    let all_day = |raw: &str| {
        raw.replace(";TZID=America/New_York:", ";VALUE=DATE:")
            .replace("T100000", "")
            .replace(
                "DTEND;VALUE=DATE:20261215T110000",
                "DTEND;VALUE=DATE:20261216",
            )
            .replace(
                "DTEND;VALUE=DATE:20270112T110000",
                "DTEND;VALUE=DATE:20270113",
            )
            .replace("UNTIL=20270112T145959Z", "UNTIL=20270111")
    };
    let old = called_off(ruled("FREQ=WEEKLY", NY));
    let head = called_off(head()).replace("UNTIL=20270105T", "UNTIL=20270112T");
    for [old, head, later] in [
        [old.clone(), head.clone(), later.clone()],
        [all_day(&old), all_day(&head), all_day(&later)],
    ] {
        let mut f = fixture();
        f.sync(&old);
        f.end_sync();
        f.sync(&head);
        f.sync_tail(&later);
        assert_eq!(f.notices(), [], "{later}");
        assert_eq!(f.marked(), [], "{later}");
    }
}

/// Not shortened yet, the old Series' own end says nothing of the Split.
#[test]
fn a_split_past_the_end_of_a_series_not_shortened_yet_is_compared_within_its_week() {
    let mut f = fixture();
    f.sync(&ruled("FREQ=WEEKLY;UNTIL=20261229T150000Z", NY));
    f.end_sync();
    f.sync_tail(&tail().replace("20270105T", "20261230T"));
    assert_eq!(
        time(&f.tail_changes("20261230T100000")[0]).unwrap().0,
        "2026-12-29T16:00:00/2026-12-29T17:00:00"
    );
}

/// An end of its own does not mean the old Series was shortened already.
#[test]
fn a_split_off_a_series_that_ends_anyway_is_compared_within_its_week() {
    let mut f = fixture();
    f.sync(&ruled("FREQ=WEEKLY;UNTIL=20270601T140000Z", NY));
    f.end_sync();
    f.sync_tail(&tail().replace("20270105T", "20270107T"));
    assert_eq!(
        time(&f.tail_changes("20270107T100000")[0]).unwrap().0,
        "2027-01-05T16:00:00/2027-01-05T17:00:00"
    );
}

#[test]
fn a_split_at_a_single_added_date_says_nothing() {
    let dates = "FREQ=WEEKLY;COUNT=1\r\nRDATE;TZID=America/New_York:20270601T100000";
    let mut f = fixture();
    f.sync(&ruled(dates, NY).replace("RRULE:FREQ=WEEKLY;COUNT=1\r\n", ""));
    f.end_sync();
    f.sync_tail(
        &tail()
            .replace("20270105T", "20270601T")
            .replace("RRULE:FREQ=WEEKLY\r\n", ""),
    );
    assert_eq!(f.notices(), []);
}

/// Another time of day does not make another spelling another rule.
#[test]
fn a_respelled_rule_says_nothing_beside_a_changed_time() {
    for (start, end) in [("T100000", "T113000"), ("T120000", "T130000")] {
        let mut f = fixture();
        f.sync(&ruled("FREQ=MONTHLY;BYDAY=3TU", NY));
        f.sync(
            &ruled("FREQ=MONTHLY;BYDAY=TU;BYSETPOS=3", NY)
                .replace("T110000", end)
                .replace("T100000", start),
        );
        let changes = f.changes(Some(&format!("20261215{start}")));
        assert!(changes[0].time.is_some());
        assert_eq!(repeat(&changes[0]), None);
    }
}

/// A pull that stored the old Series and then failed still showed it.
#[test]
fn a_split_after_an_unfinished_pull_is_told() {
    let mut f = fixture();
    f.end_sync();
    f.sync(&ruled("FREQ=WEEKLY", NY));
    f.store.begin_pull(f.cal);
    f.sync_tail(&tail().replace("Room 1", "Room 2"));
    assert_eq!(f.notices().len(), 1);
}

#[test]
fn a_rule_by_the_minute_is_told_without_following_it() {
    let started = std::time::Instant::now();
    let mut f = fixture();
    f.sync(&ruled("FREQ=MINUTELY;COUNT=3", NY));
    f.sync(&ruled("FREQ=MINUTELY;INTERVAL=5;COUNT=3", NY));
    assert_eq!(f.notices().len(), 1);
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}
