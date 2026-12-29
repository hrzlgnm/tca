// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The iCalendar fixture corpus (ADR 0003): every upgrade or fork of the
//! iCalendar crate must pass it. It checks byte round-trips, Occurrences,
//! Reminder times and minimal edit diffs through `tca_core::ical`, the only
//! code that sees the crate.
//!
//! The corpus is every `.ics` file in `tests/ical-corpus/` plus the Radicale
//! seed Calendar, so a new fixture is round-tripped as soon as it is added.

use std::{fs, path::PathBuf};

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use tca_core::ical::{
    AttendeeChange, AttendeeRole, Changes, Edit, EditError, EffectiveWeekdays, EventResource,
    EventTransparency, Occurrence, Recurrence, RecurrenceChange, RecurrenceEnd,
    RecurrenceFrequency, RecurrenceKind, Reminder, When,
};

/// Asserts `event` serializes canonically: parsing its bytes yields them
/// unchanged, so a read-back of a PUT can be settled by comparison.
fn assert_canonical(event: &EventResource) {
    let written = event.to_bytes();
    assert_eq!(EventResource::parse(&written).unwrap().to_bytes(), written);
}

fn corpus_dirs() -> [PathBuf; 2] {
    let tests = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    [
        tests.join("ical-corpus"),
        tests.join("radicale/seed/collection-root/tca/seed"),
    ]
}

fn corpus() -> Vec<(PathBuf, String)> {
    let mut files: Vec<_> = corpus_dirs()
        .iter()
        .flat_map(|dir| fs::read_dir(dir).expect("corpus dir"))
        .map(|entry| entry.expect("corpus entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "ics"))
        .map(|path| {
            let raw = fs::read_to_string(&path).expect("fixture is UTF-8");
            (path, raw)
        })
        .collect();
    files.sort();
    files
}

#[test]
fn every_fixture_round_trips_byte_for_byte() {
    let files = corpus();
    assert!(files.len() >= 4, "corpus went missing: {files:?}");
    for (path, raw) in files {
        let resource = EventResource::parse(raw.clone())
            .unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        assert_eq!(
            String::from_utf8(resource.to_bytes()).unwrap(),
            raw,
            "{}",
            path.display()
        );
    }
}

fn fixture(name: &str) -> EventResource {
    let path = corpus_dirs()
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|path| path.exists())
        .unwrap_or_else(|| panic!("no fixture {name}"));
    EventResource::parse(fs::read(path).unwrap()).unwrap()
}

fn ts(at: &str) -> Timestamp {
    at.parse().unwrap()
}

fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap()
}

fn timed(start: &str, end: &str, summary: &str, overridden: bool) -> Occurrence {
    Occurrence {
        when: When::Timed {
            start: ts(start),
            end: ts(end),
        },
        summary: summary.into(),
        overridden,
    }
}

fn all_day(start: Date, end: Date, summary: &str, overridden: bool) -> Occurrence {
    Occurrence {
        when: When::AllDay { start, end },
        summary: summary.into(),
        overridden,
    }
}

fn date(y: i16, m: i8, d: i8) -> Date {
    jiff::civil::date(y, m, d)
}

#[test]
fn timed_series_places_overrides_and_skips_excluded_dates() {
    let series = fixture("weekly-timed-series.ics");
    let window = ts("2027-01-01T00:00Z")..ts("2027-02-01T00:00Z");
    let s = "Weekly timed series";
    assert_eq!(
        series.occurrences(window, &zone("Europe/Berlin")),
        vec![
            timed("2027-01-05T09:00Z", "2027-01-05T09:30Z", s, false),
            timed("2027-01-12T10:30Z", "2027-01-12T11:00Z", s, true),
            timed("2027-01-26T09:00Z", "2027-01-26T09:30Z", s, false),
        ]
    );
}

#[test]
fn timed_series_follows_its_zone_across_dst_and_stops_at_until() {
    let series = fixture("weekly-timed-series.ics");
    let window = ts("2027-04-01T00:00Z")..ts("2027-06-01T00:00Z");
    let starts: Vec<_> = series
        .occurrences(window, &zone("America/New_York"))
        .into_iter()
        .map(|occurrence| occurrence.when)
        .collect();
    let at = |day: &str| When::Timed {
        start: ts(&format!("2027-04-{day}T08:00Z")),
        end: ts(&format!("2027-04-{day}T08:30Z")),
    };
    assert_eq!(starts, vec![at("06"), at("13"), at("20"), at("27")]);
}

#[test]
fn all_day_series_keeps_dates_and_override_details() {
    let series = fixture("weekly-allday-series.ics");
    let window = ts("2027-01-01T00:00Z")..ts("2027-03-01T00:00Z");
    let s = "Weekly all-day series";
    let expected = vec![
        all_day(date(2027, 1, 4), date(2027, 1, 5), s, false),
        all_day(date(2027, 1, 12), date(2027, 1, 13), s, true),
        all_day(
            date(2027, 1, 18),
            date(2027, 1, 19),
            "Weekly all-day series (renamed)",
            true,
        ),
        all_day(date(2027, 2, 1), date(2027, 2, 2), s, false),
        all_day(date(2027, 2, 8), date(2027, 2, 9), s, false),
        all_day(date(2027, 2, 15), date(2027, 2, 16), s, false),
        all_day(date(2027, 2, 22), date(2027, 2, 23), s, false),
    ];
    // An All-day Event lands on the same dates in every zone.
    for display in ["Europe/Berlin", "Pacific/Auckland", "America/Los_Angeles"] {
        assert_eq!(
            series.occurrences(window.clone(), &zone(display)),
            expected,
            "{display}"
        );
    }
}

#[test]
fn two_day_all_day_event_spans_both_dates() {
    let event = fixture("two-day-allday.ics");
    let window = ts("2027-01-15T12:00Z")..ts("2027-01-15T13:00Z");
    assert_eq!(
        event.occurrences(window, &zone("Europe/Berlin")),
        vec![all_day(
            date(2027, 1, 14),
            date(2027, 1, 16),
            "Two-day all-day event",
            false
        )]
    );
}

#[test]
fn floating_time_happens_at_that_clock_time_in_the_display_zone() {
    let event = fixture("floating-lf-only.ics");
    let window = ts("2027-01-01T00:00Z")..ts("2027-02-01T00:00Z");
    let s = "Floating time, LF line endings";
    assert_eq!(
        event.occurrences(window.clone(), &zone("Europe/Berlin")),
        vec![timed("2027-01-05T08:00Z", "2027-01-05T08:45Z", s, false)]
    );
    assert_eq!(
        event.occurrences(window, &zone("America/New_York")),
        vec![timed("2027-01-05T14:00Z", "2027-01-05T14:45Z", s, false)]
    );
}

#[test]
fn window_excludes_occurrences_outside_it() {
    let event = fixture("invitation.ics");
    let berlin = zone("Europe/Berlin");
    assert!(
        event
            .occurrences(ts("2027-01-13T14:00Z")..ts("2027-01-14T00:00Z"), &berlin)
            .is_empty(),
        "an Occurrence ending where the window starts is outside it"
    );
    assert_eq!(
        event
            .occurrences(ts("2027-01-13T13:59Z")..ts("2027-01-14T00:00Z"), &berlin)
            .len(),
        1
    );
}

fn reminder(at: &str, summary: &str) -> Reminder {
    Reminder {
        at: ts(at),
        summary: summary.into(),
        recurrence_id: None,
        acknowledged: None,
    }
}

fn recurring_reminder(at: &str, summary: &str, recurrence_id: &str) -> Reminder {
    Reminder {
        at: ts(at),
        summary: summary.into(),
        recurrence_id: Some(recurrence_id.into()),
        acknowledged: None,
    }
}

#[test]
fn reminders_fire_before_each_occurrence_and_follow_overrides() {
    // Europe/Berlin is defined by no VTIMEZONE here: the bundled database
    // supplies it.
    let series = fixture("reminder-series-db-zone.ics");
    let window = ts("2027-03-01T00:00Z")..ts("2027-04-01T00:00Z");
    assert_eq!(
        series.reminders(window, &zone("America/New_York")),
        vec![
            recurring_reminder("2027-03-01T07:45Z", "Standup", "20270301T090000"),
            recurring_reminder("2027-03-08T13:55Z", "Moved standup", "20270308T090000",),
            recurring_reminder("2027-03-15T07:45Z", "Standup", "20270315T090000"),
        ]
    );
}

#[test]
fn a_reminder_on_an_override_the_rule_no_longer_generates_stays_quiet() {
    // The weekly rule generates March 1, 8 and 15. The Override at March 2
    // is retained in the resource but hidden from the calendar, so its alarm
    // (which would fire at 07:45Z on March 2) stays quiet, while the Override
    // the rule does generate still fires.
    let series = fixture("reminder-series-stale-override.ics");
    let window = ts("2027-03-01T00:00Z")..ts("2027-04-01T00:00Z");
    // The Override is retained in the resource, only hidden from the grid.
    assert!(
        String::from_utf8_lossy(&series.to_bytes()).contains("Ghost standup"),
        "the Override is retained, not dropped"
    );
    assert!(
        series
            .placed(window.clone(), &zone("Europe/Berlin"))
            .iter()
            .all(|placed| placed.recurrence_id.as_deref() != Some("20270302T090000"))
    );
    assert_eq!(
        series.reminders(window, &zone("Europe/Berlin")),
        vec![
            recurring_reminder("2027-03-01T07:45Z", "Standup", "20270301T090000"),
            recurring_reminder("2027-03-08T13:55Z", "Moved standup", "20270308T090000"),
            recurring_reminder("2027-03-15T07:45Z", "Standup", "20270315T090000"),
        ]
    );
}

#[test]
fn reminders_outside_the_window_are_left_out() {
    let series = fixture("reminder-series-db-zone.ics");
    let window = ts("2027-03-07T00:00Z")..ts("2027-03-15T07:45Z");
    assert_eq!(
        series.reminders(window, &zone("Europe/Berlin")),
        vec![recurring_reminder(
            "2027-03-08T13:55Z",
            "Moved standup",
            "20270308T090000",
        )]
    );
}

#[test]
fn all_day_reminder_counts_from_midnight_in_the_display_zone() {
    let event = fixture("reminder-allday.ics");
    let window = ts("2027-03-01T00:00Z")..ts("2027-04-01T00:00Z");
    assert_eq!(
        event.reminders(window.clone(), &zone("Europe/Berlin")),
        vec![reminder("2027-03-09T11:00Z", "Deadline")]
    );
    assert_eq!(
        event.reminders(window, &zone("America/New_York")),
        vec![reminder("2027-03-09T17:00Z", "Deadline")]
    );
}

/// The lines `after` replaced in `before`: the differing run left once the
/// common leading and trailing lines are cut off.
fn changed_lines(before: &[u8], after: &[u8]) -> (Vec<String>, Vec<String>) {
    let lines = |bytes: &[u8]| -> Vec<String> {
        String::from_utf8(bytes.to_vec())
            .unwrap()
            .split_inclusive('\n')
            .map(str::to_owned)
            .collect()
    };
    let (mut before, mut after) = (lines(before), lines(after));
    let head = before
        .iter()
        .zip(&after)
        .take_while(|(b, a)| b == a)
        .count();
    before.drain(..head);
    after.drain(..head);
    while before.last().is_some() && before.last() == after.last() {
        before.pop();
        after.pop();
    }
    (before, after)
}

#[test]
fn renaming_a_series_changes_only_its_summary_line() {
    let raw = fs::read(corpus_dirs()[1].join("weekly-timed-series.ics")).unwrap();
    let mut series = EventResource::parse(&raw).unwrap();
    series
        .try_apply(&Edit::SetSummary("Team sync, weekly".into()))
        .unwrap();
    // The Override carries the same summary and keeps it: only the Series'
    // own line changes.
    assert_eq!(
        changed_lines(&raw, &series.to_bytes()),
        (
            vec!["SUMMARY:Weekly timed series\r\n".into()],
            vec!["SUMMARY:Team sync\\, weekly\r\n".into()],
        )
    );
    let window = ts("2027-01-01T00:00Z")..ts("2027-01-13T00:00Z");
    let summaries: Vec<_> = series
        .occurrences(window, &zone("Europe/Berlin"))
        .into_iter()
        .map(|occurrence| occurrence.summary)
        .collect();
    assert_eq!(summaries, ["Team sync, weekly", "Weekly timed series"]);
}

#[test]
fn a_long_summary_replaces_a_folded_one_and_is_folded_again() {
    let raw = fs::read(corpus_dirs()[0].join("quirks-crlf.ics")).unwrap();
    let mut event = EventResource::parse(&raw).unwrap();
    let long = "A much longer summary that will certainly not fit on one line of \
                seventy-five octets, so it must be folded again";
    event.try_apply(&Edit::SetSummary(long.into())).unwrap();
    let after = event.to_bytes();

    let (removed, added) = changed_lines(&raw, &after);
    assert_eq!(
        removed,
        [
            "SUMMARY:A summary long enough that this client folded it at an odd po\r\n",
            " int\\, with an escaped comma\r\n",
        ]
    );
    let unfolded = added.concat().replace("\r\n ", "");
    // TEXT escapes its commas (RFC 5545 3.3.11).
    assert_eq!(
        unfolded,
        format!("SUMMARY:{}\r\n", long.replace(',', "\\,"))
    );
    for line in &added {
        assert!(line.len() <= 75 + 2, "an unfolded line: {line:?}");
    }
}

#[test]
fn a_summary_is_added_where_there_was_none() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//inline//EN\r\n\
               BEGIN:VEVENT\r\nUID:no-summary@tca.test\r\nDTSTAMP:20270101T000000Z\r\n\
               DTSTART:20270104T080000Z\r\n\
               BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\n\
               END:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    event.try_apply(&Edit::SetSummary("Named".into())).unwrap();
    // Properties come before subcomponents (RFC 5545 3.6).
    assert_eq!(
        String::from_utf8(event.to_bytes()).unwrap(),
        raw.replace("BEGIN:VALARM", "SUMMARY:Named\r\nBEGIN:VALARM")
    );
}

#[test]
fn a_reply_changes_only_that_attendees_partstat() {
    let raw = fs::read(corpus_dirs()[1].join("invitation.ics")).unwrap();
    let mut invitation = EventResource::parse(&raw).unwrap();
    invitation
        .try_apply(&Edit::SetPartstat {
            attendee: "mailto:tca@example.com".into(),
            partstat: "ACCEPTED".into(),
            recurrence_id: String::new(),
            resend: false,
            uid: String::new(),
        })
        .unwrap();
    // The organizer's line and every other byte stay as the server sent them.
    // The rewritten line is long, so it folds again — unfolded it is whole.
    let (removed, added) = changed_lines(&raw, &invitation.to_bytes());
    assert_eq!(
        removed,
        ["ATTENDEE;CN=tca;PARTSTAT=NEEDS-ACTION;ROLE=REQ-PARTICIPANT;RSVP=TRUE:mailto:tca@example.com\r\n".to_owned()]
    );
    assert_eq!(
        added.concat().replace("\r\n ", ""),
        "ATTENDEE;CN=tca;PARTSTAT=ACCEPTED;ROLE=REQ-PARTICIPANT;RSVP=TRUE:mailto:tca@example.com\r\n"
    );
}

#[test]
fn a_reply_without_a_partstat_parameter_adds_one_to_the_line() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//inline//EN\r\n\
                BEGIN:VEVENT\r\nUID:asked@tca.test\r\nDTSTAMP:20270101T000000Z\r\n\
                DTSTART:20270104T080000Z\r\n\
                ORGANIZER:mailto:boss@example.org\r\n\
                ATTENDEE;RSVP=TRUE:mailto:me@example.com\r\n\
                END:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut invitation = EventResource::parse(raw).unwrap();
    invitation
        .try_apply(&Edit::SetPartstat {
            attendee: "mailto:me@example.com".into(),
            partstat: "TENTATIVE".into(),
            recurrence_id: String::new(),
            resend: false,
            uid: String::new(),
        })
        .unwrap();
    assert_eq!(
        String::from_utf8(invitation.to_bytes()).unwrap(),
        raw.replace(
            "ATTENDEE;RSVP=TRUE:",
            "ATTENDEE;RSVP=TRUE;PARTSTAT=TENTATIVE:"
        )
    );
}

#[test]
fn a_reply_to_an_attendee_who_left_the_event_cannot_apply() {
    let raw = fs::read(corpus_dirs()[1].join("invitation.ics")).unwrap();
    let mut invitation = EventResource::parse(&raw).unwrap();
    assert_eq!(
        invitation.try_apply(&Edit::SetPartstat {
            attendee: "mailto:gone@example.com".into(),
            partstat: "ACCEPTED".into(),
            recurrence_id: String::new(),
            resend: false,
            uid: String::new(),
        }),
        Err(tca_core::ical::EditError::AttendeeGone)
    );
    // A change that cannot apply leaves every byte alone.
    assert_eq!(invitation.to_bytes(), raw);
}

#[test]
fn a_resend_marks_the_organizer_line_and_never_sticks() {
    let raw = fs::read(corpus_dirs()[1].join("invitation.ics")).unwrap();
    let mut invitation = EventResource::parse(&raw).unwrap();
    assert!(invitation.force_send_reply(""));
    // The ORGANIZER line carries the request (RFC 6638 §7.2); nothing else
    // changed.
    let (removed, added) = changed_lines(&raw, &invitation.to_bytes());
    let added = added.concat().replace("\r\n ", "");
    assert_eq!(removed.len(), 1);
    assert!(added.starts_with("ORGANIZER"), "{added:?}");
    assert!(added.contains("SCHEDULE-FORCE-SEND=REPLY"), "{added:?}");
    // A delivery instruction, never part of the canonical copy.
    assert!(invitation.strip_schedule_force_send());
    assert_eq!(invitation.to_bytes(), raw);
    assert!(!invitation.strip_schedule_force_send());
}

#[test]
fn a_scoped_resend_marks_only_that_occurrences_organizer() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//inline//EN\r\n\
                BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20270101T000000Z\r\n\
                DTSTART:20270105T090000Z\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\n\
                ORGANIZER;CN=Boss:mailto:boss@example.org\r\n\
                ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.com\r\n\
                END:VEVENT\r\n\
                BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20270101T000000Z\r\n\
                RECURRENCE-ID:20270112T090000Z\r\nDTSTART:20270112T100000Z\r\n\
                ORGANIZER;CN=Chair:mailto:boss@example.org\r\n\
                ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.com\r\n\
                END:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut series = EventResource::parse(raw).unwrap();
    assert!(series.force_send_reply("20270112T090000Z"));
    let marked = String::from_utf8(series.to_bytes()).unwrap();
    let unfolded = marked.replace("\r\n ", "");
    let (removed, added) = changed_lines(raw.as_bytes(), marked.as_bytes());
    assert_eq!(removed.len(), 1);
    // The Override's line, told apart by its CN from the Primary's, carries
    // the request; the Primary's stays untouched.
    let added = added.concat().replace("\r\n ", "");
    assert!(added.starts_with("ORGANIZER;CN=Chair"), "{added:?}");
    assert!(added.contains("SCHEDULE-FORCE-SEND=REPLY"), "{added:?}");
    assert!(
        unfolded.contains("ORGANIZER;CN=Boss:mailto:boss@example.org"),
        "{unfolded}"
    );
    assert_eq!(unfolded.matches("SCHEDULE-FORCE-SEND").count(), 1);

    // A scoped id with no Override marks nothing: never the Primary.
    let mut probe = EventResource::parse(raw).unwrap();
    assert!(!probe.force_send_reply("20270119T090000Z"));
    assert_eq!(probe.to_bytes(), raw.as_bytes());
}

#[test]
fn a_split_truncates_the_old_series_at_the_cut() {
    let raw = fs::read(corpus_dirs()[1].join("weekly-timed-series.ics")).unwrap();
    let mut series = EventResource::parse(&raw).unwrap();
    series.truncate_at("20270126T100000").unwrap();
    // The cut Occurrence's identity is 10:00 Berlin; the last kept one
    // before it is the Jan 12 Override (09:00 UTC), so that is the bound.
    // The Override and the EXDATE before the cut stay where they were.
    assert_eq!(
        changed_lines(&raw, &series.to_bytes()),
        (
            vec!["RRULE:FREQ=WEEKLY;UNTIL=20270427T080000Z\r\n".into()],
            vec!["RRULE:FREQ=WEEKLY;UNTIL=20270119T090000Z\r\n".into()],
        )
    );
    let window = ts("2027-01-01T00:00Z")..ts("2027-03-01T00:00Z");
    let s = "Weekly timed series";
    assert_eq!(
        series.occurrences(window, &zone("Europe/Berlin")),
        vec![
            timed("2027-01-05T09:00Z", "2027-01-05T09:30Z", s, false),
            timed("2027-01-12T10:30Z", "2027-01-12T11:00Z", s, true),
        ]
    );
    // Truncating again changes nothing: the replay after a crash may find
    // the truncate already landed.
    let once = series.to_bytes();
    series.truncate_at("20270126T100000").unwrap();
    assert_eq!(series.to_bytes(), once);
}

#[test]
fn a_split_before_an_override_moves_it_and_its_exclusion_along() {
    let raw = fs::read(corpus_dirs()[1].join("weekly-timed-series.ics")).unwrap();
    let mut series = EventResource::parse(&raw).unwrap();
    series.truncate_at("20270112T100000").unwrap();
    let (removed, added) = changed_lines(&raw, &series.to_bytes());
    // The Jan 12 Override and the Jan 19 EXDATE belong to the new Series.
    assert!(removed.contains(&"EXDATE:20270119T090000Z\r\n".to_owned()));
    assert!(
        removed.contains(&"RECURRENCE-ID:20270112T090000Z\r\n".to_owned()),
        "the Override travels, the {removed:?}"
    );
    assert_eq!(
        added,
        ["RRULE:FREQ=WEEKLY;UNTIL=20270105T090000Z\r\n".to_owned()]
    );
    let window = ts("2027-01-01T00:00Z")..ts("2027-03-01T00:00Z");
    assert_eq!(
        series.occurrences(window, &zone("Europe/Berlin")),
        vec![timed(
            "2027-01-05T09:00Z",
            "2027-01-05T09:30Z",
            "Weekly timed series",
            false
        )]
    );
}

#[test]
fn a_split_composes_a_new_series_under_a_new_uid() {
    let series = fixture("weekly-timed-series.ics");
    let tail = series
        .split_tail("20270126T100000", "split-tail@tca")
        .unwrap();
    let new = EventResource::parse(&tail).unwrap();
    assert_eq!(new.uid(), "split-tail@tca");
    let text = String::from_utf8(tail.clone()).unwrap();
    assert!(text.contains("BEGIN:VTIMEZONE"), "the zone travels");
    assert!(text.contains("DTSTART;TZID=Europe/Berlin:20270126T100000\r\n"));
    assert!(text.contains("DTEND;TZID=Europe/Berlin:20270126T103000\r\n"));
    // The old end stands: the tail runs to the same UNTIL, and the old
    // Series' EXDATE and Override, both before the cut, do not travel.
    assert!(text.contains("RRULE:FREQ=WEEKLY;UNTIL=20270427T080000Z\r\n"));
    assert!(!text.contains("EXDATE"));
    assert!(!text.contains("RECURRENCE-ID"));
    let window = ts("2027-01-20T00:00Z")..ts("2027-02-15T00:00Z");
    let s = "Weekly timed series";
    assert_eq!(
        new.occurrences(window, &zone("Europe/Berlin")),
        vec![
            timed("2027-01-26T09:00Z", "2027-01-26T09:30Z", s, false),
            timed("2027-02-02T09:00Z", "2027-02-02T09:30Z", s, false),
            timed("2027-02-09T09:00Z", "2027-02-09T09:30Z", s, false),
        ]
    );
}

#[test]
fn a_split_at_an_overridden_occurrence_keeps_the_override_in_the_tail() {
    let series = fixture("weekly-timed-series.ics");
    let tail = series
        .split_tail("20270112T100000", "split-tail@tca")
        .unwrap();
    let new = EventResource::parse(&tail).unwrap();
    let text = String::from_utf8(tail).unwrap();
    // The new Series' Primary starts at the cut Occurrence's rule time; its
    // Override and the EXDATE after the cut travel verbatim.
    assert!(text.contains("DTSTART;TZID=Europe/Berlin:20270112T100000\r\n"));
    assert!(text.contains("RECURRENCE-ID:20270112T090000Z\r\n"));
    assert!(text.contains("EXDATE:20270119T090000Z\r\n"));
    let window = ts("2027-01-10T00:00Z")..ts("2027-02-01T00:00Z");
    let s = "Weekly timed series";
    assert_eq!(
        new.occurrences(window, &zone("Europe/Berlin")),
        vec![
            timed("2027-01-12T10:30Z", "2027-01-12T11:00Z", s, true),
            timed("2027-01-26T09:00Z", "2027-01-26T09:30Z", s, false),
        ]
    );
}

#[test]
fn a_one_off_event_or_a_bad_cut_cannot_be_split() {
    let mut event = fixture("invitation.ics");
    assert_eq!(
        event.truncate_at("20270113T130000"),
        Err(tca_core::ical::SplitError::NotSeries)
    );
    assert_eq!(
        event.split_tail("20270113T130000", "tail@tca"),
        Err(tca_core::ical::SplitError::NotSeries)
    );

    let mut series = fixture("weekly-timed-series.ics");
    assert_eq!(
        series.truncate_at("not a date"),
        Err(tca_core::ical::SplitError::BadCut)
    );
    assert_eq!(
        series.split_tail("20270132T100000", "tail@tca"),
        Err(tca_core::ical::SplitError::BadCut)
    );
    // A date the rule never generates is not an Occurrence to cut at.
    assert_eq!(
        series.split_tail("20270127T100000", "tail@tca"),
        Err(tca_core::ical::SplitError::CutGone)
    );
}

#[test]
fn resources_that_are_not_one_event_are_refused() {
    let wrap = |body: &str| format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n");
    let todo = wrap("BEGIN:VTODO\r\nUID:t@tca.test\r\nEND:VTODO\r\n");
    let no_uid = wrap("BEGIN:VEVENT\r\nDTSTART:20270104T080000Z\r\nEND:VEVENT\r\n");
    let two_uids = wrap(
        "BEGIN:VEVENT\r\nUID:a@tca.test\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:b@tca.test\r\nEND:VEVENT\r\n",
    );
    for raw in [todo.as_str(), &no_uid, &two_uids, "not iCalendar at all"] {
        assert!(EventResource::parse(raw).is_err(), "{raw:?}");
    }
}

fn calendar(body: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//inline//EN\r\n{body}END:VCALENDAR\r\n"
    )
}

#[test]
fn a_resource_holding_only_an_override_can_be_read_and_renamed() {
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:orphan@tca.test\r\nRECURRENCE-ID:20270112T090000Z\r\n\
         DTSTART:20270112T100000Z\r\nDTEND:20270112T110000Z\r\nSUMMARY:One instance\r\n\
         END:VEVENT\r\n",
    );
    let mut event = EventResource::parse(&raw).unwrap();
    event
        .try_apply(&Edit::SetSummary("Renamed".into()))
        .unwrap();
    assert_eq!(
        String::from_utf8(event.to_bytes()).unwrap(),
        raw.replace("SUMMARY:One instance", "SUMMARY:Renamed")
    );
}

#[test]
fn occurrences_come_in_time_order_when_an_override_moves_one_past_others() {
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:moved@tca.test\r\nDTSTART:20270105T090000Z\r\n\
         DTEND:20270105T093000Z\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:moved@tca.test\r\nRECURRENCE-ID:20270112T090000Z\r\n\
         DTSTART:20270130T090000Z\r\nDTEND:20270130T093000Z\r\nSUMMARY:Moved\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(raw).unwrap();
    let window = ts("2027-01-01T00:00Z")..ts("2027-02-01T00:00Z");
    let summaries: Vec<_> = series
        .occurrences(window, &zone("Europe/Berlin"))
        .into_iter()
        .map(|occurrence| occurrence.summary)
        .collect();
    assert_eq!(summaries, ["Weekly", "Weekly", "Weekly", "Moved"]);
}

#[test]
fn an_unreadable_override_does_not_rename_the_series() {
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:bad-override@tca.test\r\nDTSTART:20270105T090000Z\r\n\
         DTEND:20270105T093000Z\r\nSUMMARY:Standup\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:bad-override@tca.test\r\nRECURRENCE-ID:garbage\r\n\
         SUMMARY:Broken override\r\nEND:VEVENT\r\n",
    );
    let event = EventResource::parse(raw).unwrap();
    let window = ts("2027-01-01T00:00Z")..ts("2027-02-01T00:00Z");
    assert_eq!(
        event.occurrences(window, &zone("Europe/Berlin"))[0].summary,
        "Standup"
    );
}

#[test]
fn dates_at_the_end_of_time_do_not_panic() {
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:end@tca.test\r\nDTSTART;VALUE=DATE:99991231\r\n\
         SUMMARY:Last day\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:PT1H\r\nEND:VALARM\r\n\
         END:VEVENT\r\n",
    );
    let event = EventResource::parse(raw).unwrap();
    let berlin = zone("Europe/Berlin");
    let all_time = Timestamp::MIN..Timestamp::MAX;
    event.occurrences(all_time.clone(), &berlin);
    event.reminders(all_time, &berlin);
}

#[test]
fn a_resource_with_two_series_primaries_is_refused() {
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:twice@tca.test\r\nSEQUENCE:0\r\nSUMMARY:Old\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:twice@tca.test\r\nSEQUENCE:1\r\nSUMMARY:New\r\nEND:VEVENT\r\n",
    );
    assert!(EventResource::parse(raw).is_err());
}

// Recorded from Nextcloud (Calendar app 6.7.1) and SOGo 5.11.2, redacted
// with same-length replacements so every fold stays where the server put it.

#[test]
fn nextcloud_all_day_series_with_moved_renamed_and_excluded_occurrences() {
    let series = fixture("nextcloud-weekly-allday-series.ics");
    let window = ts("2026-12-14T00:00Z")..ts("2027-01-19T00:00Z");
    assert_eq!(
        series.occurrences(window, &zone("Europe/Berlin")),
        vec![
            all_day(date(2026, 12, 14), date(2026, 12, 15), "Weekly", false),
            all_day(date(2026, 12, 22), date(2026, 12, 23), "Weekly", true),
            all_day(date(2026, 12, 28), date(2026, 12, 29), "Rename", true),
            all_day(date(2027, 1, 11), date(2027, 1, 12), "Weekly", false),
            all_day(date(2027, 1, 18), date(2027, 1, 19), "Weekly", false),
        ]
    );
}

#[test]
fn reminder_offsets_replace_existing_valarms() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:reminders@tca\r\nDTSTAMP:20261201T000000Z\r\nDTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Planning\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Old\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    event
        .try_apply(&Edit::Update(Changes {
            reminders: Some(vec![15, 60]),
            ..Changes::default()
        }))
        .unwrap();
    let bytes = String::from_utf8(event.to_bytes()).unwrap();
    assert_eq!(bytes.matches("BEGIN:VALARM").count(), 2);
    assert!(bytes.contains("TRIGGER:-PT15M"));
    assert!(bytes.contains("TRIGGER:-PT60M"));
    assert!(!bytes.contains("Old"));
}

#[test]
fn sogo_timed_series_with_utc_exdate_and_override() {
    let series = fixture("sogo-weekly-timed-series.ics");
    let window = ts("2026-12-14T00:00Z")..ts("2027-01-12T00:00Z");
    let at = |day: &str, overridden| {
        timed(
            &format!("{day}T08:00Z"),
            &format!("{day}T08:30Z"),
            "Weekly",
            overridden,
        )
    };
    assert_eq!(
        series.occurrences(window.clone(), &zone("Europe/Berlin")),
        vec![
            at("2026-12-14", false),
            at("2026-12-22", true),
            at("2027-01-04", false),
            at("2027-01-11", false),
        ]
    );
    // The Series and its Override each carry a five-minute VALARM.
    assert_eq!(
        series.reminders(window, &zone("Europe/Berlin")),
        [
            ("2026-12-14", "20261214T090000"),
            ("2026-12-22", "20261221T090000"),
            ("2027-01-04", "20270104T090000"),
            ("2027-01-11", "20270111T090000"),
        ]
        .map(|(day, recurrence)| {
            recurring_reminder(&format!("{day}T07:55Z"), "Weekly", recurrence)
        })
    );
}

#[test]
fn sogo_all_day_reminder_fires_before_midnight_in_the_display_zone() {
    let event = fixture("sogo-two-day-allday.ics");
    let window = ts("2026-12-01T00:00Z")..ts("2027-01-01T00:00Z");
    let berlin = zone("Europe/Berlin");
    assert_eq!(
        event.occurrences(window.clone(), &berlin),
        vec![all_day(
            date(2026, 12, 16),
            date(2026, 12, 18),
            "2 Days",
            false
        )]
    );
    assert_eq!(
        event.reminders(window, &berlin),
        vec![reminder("2026-12-15T22:55Z", "2 Days")]
    );
}

#[test]
fn invitation_is_placed_in_its_organizers_zone() {
    let window = ts("2026-12-01T00:00Z")..ts("2027-01-01T00:00Z");
    for name in ["nextcloud-invitation.ics", "sogo-invitation-organizer.ics"] {
        assert_eq!(
            fixture(name).occurrences(window.clone(), &zone("America/New_York")),
            vec![timed(
                "2026-12-15T07:00Z",
                "2026-12-15T07:45Z",
                "invite posteo and nextcloud",
                false
            )],
            "{name}"
        );
    }
}

#[test]
fn renaming_a_nextcloud_event_keeps_its_missing_final_line_ending() {
    let raw = fs::read(corpus_dirs()[0].join("nextcloud-two-day-allday.ics")).unwrap();
    assert!(raw.ends_with(b"END:VCALENDAR"), "Nextcloud's own quirk");
    let mut event = EventResource::parse(&raw).unwrap();
    event
        .try_apply(&Edit::SetSummary("Two days".into()))
        .unwrap();
    let after = event.to_bytes();
    assert_eq!(
        changed_lines(&raw, &after),
        (
            vec!["SUMMARY:2 Days\r\n".into()],
            vec!["SUMMARY:Two days\r\n".into()]
        )
    );
    assert!(after.ends_with(b"END:VCALENDAR"));
}

#[test]
fn an_invitation_with_a_mailto_organizer_reads_as_read_only() {
    // ORGANIZER decodes as a calendar address, not text: presence by
    // property kind is what the read-only guard must see.
    let invitation = fixture("invitation.ics");
    assert!(invitation.organizer_with_attendees());
    let own = EventResource::parse(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//inline//EN\r\n\
         BEGIN:VEVENT\r\nUID:solo@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270104T080000Z\r\nSUMMARY:Solo\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    assert!(!own.organizer_with_attendees());
}

#[test]
fn a_split_accepts_a_utc_cut_on_a_utc_series() {
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:utc@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=6\r\nSUMMARY:UTC weekly\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    series.truncate_at("20270126T090000Z").unwrap();
    let head = String::from_utf8(series.to_bytes()).unwrap();
    assert!(head.contains("UNTIL=20270119T090000Z"), "{head}");
    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20270126T090000Z", "utc-tail@tca")
        .unwrap();
    let tail = EventResource::parse(&tail).unwrap();
    let window = ts("2027-01-20T00:00Z")..ts("2027-03-01T00:00Z");
    assert_eq!(tail.occurrences(window, &zone("UTC")).len(), 3);
}

#[test]
fn a_split_partitions_rdate_values_at_the_cut() {
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:dated@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\n\
         RRULE:FREQ=DAILY;COUNT=20\r\nRDATE:20270107T090000Z,20270120T090000Z\r\n\
         SUMMARY:Dated\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    series.truncate_at("20270110T090000").unwrap();
    let head = String::from_utf8(series.to_bytes()).unwrap();
    assert!(
        head.contains("RDATE:20270107T090000Z"),
        "before stays: {head}"
    );
    assert!(!head.contains("20270120"), "after travels: {head}");

    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20270110T090000", "dated-tail@tca")
        .unwrap();
    let tail = String::from_utf8(tail).unwrap();
    assert!(
        tail.contains("RDATE:20270120T090000Z"),
        "after travels: {tail}"
    );
    assert!(!tail.contains("20270107"), "before stays: {tail}");
}

#[test]
fn a_split_partitions_by_an_embedded_custom_zone() {
    // The zone exists only as this resource's VTIMEZONE: the 10:00 cut on
    // the Series' clock is 08:00Z, and the Override naming 08:00Z belongs
    // to the tail.
    let raw = calendar(
        "BEGIN:VTIMEZONE\r\nTZID:Custom/Plus2\r\n\
         BEGIN:STANDARD\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0200\r\nTZNAME:X\r\n\
         DTSTART:19700101T000000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
         BEGIN:VEVENT\r\nUID:custom@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART;TZID=Custom/Plus2:20270105T100000\r\nDTEND;TZID=Custom/Plus2:20270105T103000\r\n\
         RRULE:FREQ=WEEKLY;COUNT=6\r\nSUMMARY:Custom\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:custom@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         RECURRENCE-ID:20270112T080000Z\r\nDTSTART;TZID=Custom/Plus2:20270112T120000\r\n\
         DTEND;TZID=Custom/Plus2:20270112T123000\r\nSUMMARY:Custom\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    series.truncate_at("20270112T100000").unwrap();
    let head = String::from_utf8(series.to_bytes()).unwrap();
    assert!(
        !head.contains("RECURRENCE-ID"),
        "the Override moved to the tail: {head}"
    );
    assert!(head.contains("UNTIL=20270105T080000Z"), "{head}");

    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20270112T100000", "custom-tail@tca")
        .unwrap();
    let tail = String::from_utf8(tail).unwrap();
    assert!(tail.contains("RECURRENCE-ID:20270112T080000Z"), "{tail}");
    assert!(
        tail.contains("DTSTART;TZID=Custom/Plus2:20270112T100000\r\n"),
        "{tail}"
    );
}

#[test]
fn a_series_on_an_undefined_zone_cannot_be_split() {
    // No VTIMEZONE defines Nowhere/Zone and the database does not know
    // it: partitioning must refuse instead of treating the Series as
    // floating time.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:nowhere@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART;TZID=Nowhere/Zone:20270105T100000\r\nDTEND;TZID=Nowhere/Zone:20270105T103000\r\n\
         RRULE:FREQ=WEEKLY;COUNT=6\r\nSUMMARY:Nowhere\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    assert_eq!(
        series.truncate_at("20270112T100000"),
        Err(tca_core::ical::SplitError::UnresolvedZone)
    );
    assert_eq!(
        series.split_tail("20270112T100000", "nowhere-tail@tca"),
        Err(tca_core::ical::SplitError::UnresolvedZone)
    );
    // And a UTC-form cut does not sneak past either.
    assert_eq!(
        series.truncate_at("20270112T080000Z"),
        Err(tca_core::ical::SplitError::UnresolvedZone)
    );
}

#[test]
fn a_split_on_an_rdate_keeps_the_rules_phase() {
    // Daily INTERVAL=2 from Jan 5 generates 5, 7, 9. Splitting on the
    // Jan 6 RDATE must not re-phase the rule to Jan 6, 8: the tail
    // starts at the next rule Occurrence (Jan 7) and carries Jan 6 as
    // its RDATE.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:phase@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\n\
         RRULE:FREQ=DAILY;INTERVAL=2;COUNT=3\r\nRDATE:20270106T090000Z\r\n\
         SUMMARY:Phased\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20270106T090000", "phase-tail@tca")
        .unwrap();
    let tail = EventResource::parse(&tail).unwrap();
    let window = ts("2027-01-01T00:00Z")..ts("2027-01-20T00:00Z");
    let starts: Vec<_> = tail
        .occurrences(window, &zone("UTC"))
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(
        starts,
        [
            ts("2027-01-06T09:00Z"),
            ts("2027-01-07T09:00Z"),
            ts("2027-01-09T09:00Z")
        ]
    );
}

#[test]
fn a_split_resolves_a_distant_cut_through_the_cut_years_zone() {
    // The Series started in 2010 in New York with no embedded
    // VTIMEZONE: the 2027 cut must convert through 2027's transitions,
    // not through DB rules that stop a decade after DTSTART.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:old@tca\r\nDTSTAMP:20100101T000000Z\r\n\
         DTSTART;TZID=America/New_York:20100104T090000\r\nDTEND;TZID=America/New_York:20100104T093000\r\n\
         RRULE:FREQ=WEEKLY;UNTIL=20280101T000000Z\r\nSUMMARY:Old\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(&raw).unwrap();
    // 13:00Z is 09:00 EDT on July 5, 2027: the same cut as civil 09:00.
    let by_z = series
        .split_tail("20270705T130000Z", "old-tail@tca")
        .unwrap();
    let text = String::from_utf8(by_z).unwrap();
    assert!(
        text.contains("DTSTART;TZID=America/New_York:20270705T090000\r\n"),
        "{text}"
    );
}

#[test]
fn counting_a_split_across_a_dst_gap_keeps_every_real_occurrence() {
    // Daily 02:30 New York, COUNT=4, from Mar 12 2027: Mar 14's 02:30
    // does not exist (spring forward) and spends no COUNT slot, so the
    // rule yields Mar 12, 13, 15, 16. Splitting on Mar 15 must leave
    // the tail Mar 15 and 16 — recounting the raw civil stream would
    // spend a slot on the fictional Mar 14 and drop Mar 16.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:dst@tca\r\nDTSTAMP:20270301T000000Z\r\n\
         DTSTART;TZID=America/New_York:20270312T023000\r\nDTEND;TZID=America/New_York:20270312T033000\r\n\
         RRULE:FREQ=DAILY;COUNT=4\r\nSUMMARY:DST\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20270315T023000", "dst-tail@tca")
        .unwrap();
    let tail = EventResource::parse(&tail).unwrap();
    let window = ts("2027-03-14T00:00Z")..ts("2027-03-18T00:00Z");
    let starts: Vec<_> = tail
        .occurrences(window, &zone("America/New_York"))
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(starts, [ts("2027-03-15T06:30Z"), ts("2027-03-16T06:30Z")]);
}

#[test]
fn a_split_tail_keeps_the_elapsed_duration_across_a_dst_jump() {
    // The Primary starts at midnight on spring-forward day in New York
    // and ends at 04:00 wall clock: civilly 4h, elapsed 3h. Later
    // Occurrences last the elapsed 3h (the crate applies a DTEND span
    // as exact seconds), so the tail's DTEND must reproduce 3 elapsed
    // hours at its own start, not the 4h civil span.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:dstspan@tca\r\nDTSTAMP:20270301T000000Z\r\n\
         DTSTART;TZID=America/New_York:20270314T000000\r\nDTEND;TZID=America/New_York:20270314T040000\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:DST span\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20270321T000000", "dstspan-tail@tca")
        .unwrap();
    let tail = EventResource::parse(&tail).unwrap();
    let window = ts("2027-03-20T00:00Z")..ts("2027-03-23T00:00Z");
    let found = tail.occurrences(window, &zone("America/New_York"));
    assert_eq!(found.len(), 1);
    match found[0].when {
        When::Timed { start, end } => {
            assert_eq!(start, ts("2027-03-21T04:00Z"));
            assert_eq!(end, ts("2027-03-21T07:00Z"), "3 elapsed hours, not 4 civil");
        }
        When::AllDay { .. } => panic!("a timed Occurrence, surely"),
    }
}

#[test]
fn a_split_tail_end_in_the_repeated_hour_is_written_in_utc() {
    // Weekly 00:30-02:30 New York (2 elapsed hours) from Oct 31 2027,
    // split at the Nov 7 occurrence (fall-back day): the tail starts
    // 00:30 EDT (04:30Z) and its end is 06:30Z — 01:30 EST, the second
    // pass through the repeated hour. Written bare under TZID it would
    // read back as 01:30 EDT (05:30Z), shortening the event an hour;
    // the end must be written in UTC with no TZID, while an end that
    // round-trips keeps its zone (see the DST tests).
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:ambiguous@tca\r\nDTSTAMP:20271001T000000Z\r\n\
         DTSTART;TZID=America/New_York:20271031T003000\r\nDTEND;TZID=America/New_York:20271031T023000\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Ambiguous\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20271107T003000", "ambiguous-tail@tca")
        .unwrap();
    let text = String::from_utf8(tail.clone()).unwrap();
    assert!(text.contains("DTEND:20271107T063000Z\r\n"), "{text}");
    assert!(!text.contains("DTEND;TZID"), "{text}");
    let tail = EventResource::parse(&tail).unwrap();
    let window = ts("2027-11-07T00:00Z")..ts("2027-11-08T00:00Z");
    let found = tail.occurrences(window, &zone("America/New_York"));
    assert_eq!(found.len(), 1);
    match found[0].when {
        When::Timed { start, end } => {
            assert_eq!(
                (start, end),
                (ts("2027-11-07T04:30Z"), ts("2027-11-07T06:30Z")),
                "two elapsed hours across the repeated hour"
            );
        }
        When::AllDay { .. } => panic!("a timed Occurrence, surely"),
    }
}

#[test]
fn truncating_uses_the_rules_own_last_occurrence_as_bound() {
    // COUNT=1 daily from Jan 5 plus RDATEs on Jan 8 and 10: cutting on
    // Jan 10 must bound the rule at Jan 5 (its only generated
    // Occurrence), not at Jan 8 (the last *visible* one) — UNTIL=Jan 8
    // with COUNT dropped would let the daily rule invent Jan 6 and 7.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:bound@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\n\
         RRULE:FREQ=DAILY;COUNT=1\r\nRDATE:20270108T090000Z,20270110T090000Z\r\n\
         SUMMARY:Bound\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    series.truncate_at("20270110T090000").unwrap();
    let window = ts("2027-01-01T00:00Z")..ts("2027-01-20T00:00Z");
    let starts: Vec<_> = series
        .occurrences(window, &zone("UTC"))
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(
        starts,
        [ts("2027-01-05T09:00Z"), ts("2027-01-08T09:00Z")],
        "Jan 5 (rule) and Jan 8 (RDATE) stay; nothing invented, Jan 10 travels"
    );
}

#[test]
fn a_split_moves_dtend_on_its_own_clock() {
    // DTSTART is New York wall time; DTEND is UTC. The event lasts 3
    // elapsed hours (00:00 EST = 05:00Z to 08:00Z). The tail's end must
    // be written in DTEND's own UTC form: Mar 21 00:00 EDT = 04:00Z,
    // +3h = 07:00Z — not DTSTART's wall time +7h.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:endclock@tca\r\nDTSTAMP:20270301T000000Z\r\n\
         DTSTART;TZID=America/New_York:20270314T000000\r\nDTEND:20270314T080000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:End clock\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20270321T000000", "endclock-tail@tca")
        .unwrap();
    let text = String::from_utf8(tail.clone()).unwrap();
    assert!(text.contains("DTEND:20270321T070000Z\r\n"), "{text}");
    let tail = EventResource::parse(&tail).unwrap();
    let window = ts("2027-03-20T00:00Z")..ts("2027-03-23T00:00Z");
    let found = tail.occurrences(window, &zone("America/New_York"));
    assert_eq!(found.len(), 1);
    match found[0].when {
        When::Timed { start, end } => {
            assert_eq!(
                (start, end),
                (ts("2027-03-21T04:00Z"), ts("2027-03-21T07:00Z"))
            );
        }
        When::AllDay { .. } => panic!("a timed Occurrence, surely"),
    }
}

#[test]
fn an_rdate_only_tail_can_be_split_again() {
    // COUNT=1 plus two RDATEs: splitting on Jan 8 leaves a rule-less
    // tail (both RDATEs). That tail is still a Series for Split
    // purposes — its Jan 10 Occurrence can be cut again.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:twice@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\n\
         RRULE:FREQ=DAILY;COUNT=1\r\nRDATE:20270108T090000Z,20270110T090000Z\r\n\
         SUMMARY:Twice\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(&raw).unwrap();
    let tail_bytes = series
        .split_tail("20270108T090000", "twice-tail@tca")
        .unwrap();
    let mut tail = EventResource::parse(&tail_bytes).unwrap();
    tail.truncate_at("20270110T090000").unwrap();
    let window = ts("2027-01-01T00:00Z")..ts("2027-01-20T00:00Z");
    let starts: Vec<_> = tail
        .occurrences(window.clone(), &zone("UTC"))
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(starts, [ts("2027-01-08T09:00Z")]);

    let tail = EventResource::parse(&tail_bytes).unwrap();
    let tail2 = tail
        .split_tail("20270110T090000", "twice-tail2@tca")
        .unwrap();
    let tail2 = EventResource::parse(&tail2).unwrap();
    let starts2: Vec<_> = tail2
        .occurrences(window, &zone("UTC"))
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(starts2, [ts("2027-01-10T09:00Z")]);
}

#[test]
fn a_split_tail_end_uses_zones_through_its_own_start_year() {
    // Yearly on the second Sunday of March from 2020, split on a 2027
    // RDATE: the tail's DTSTART lands in 2040, decades past any horizon
    // derived from start+cut. Its DTEND must still convert with 2040's
    // real transitions (04:00 EDT), not a held EST offset (03:00).
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:decades@tca\r\nDTSTAMP:20200101T000000Z\r\n\
         DTSTART;TZID=America/New_York:20200308T000000\r\nDTEND;TZID=America/New_York:20200308T040000\r\n\
         RRULE:FREQ=YEARLY;INTERVAL=20;BYMONTH=3;BYDAY=2SU\r\nRDATE;TZID=America/New_York:20270314T000000\r\n\
         SUMMARY:Decades\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20270314T000000", "decades-tail@tca")
        .unwrap();
    let text = String::from_utf8(tail).unwrap();
    assert!(
        text.contains("DTSTART;TZID=America/New_York:20400311T000000\r\n"),
        "{text}"
    );
    assert!(
        text.contains("DTEND;TZID=America/New_York:20400311T040000\r\n"),
        "{text}"
    );
}

#[test]
fn truncating_an_rdate_only_series_at_its_start_leaves_no_head_occurrence() {
    // DTSTART always occurs, rule or no rule: cutting where it stands
    // must EXDATE it out of the head, or both sides show January 5.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:headless@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\n\
         RDATE:20270108T090000Z,20270110T090000Z\r\nSUMMARY:Headless\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    series.truncate_at("20270105T090000").unwrap();
    let window = ts("2027-01-01T00:00Z")..ts("2027-01-20T00:00Z");
    assert!(series.occurrences(window.clone(), &zone("UTC")).is_empty());
    // Idempotent: the head no longer carries any RDATE or rule, yet a
    // second truncate is a no-op success with unchanged bytes — not
    // NotSeries — while a true one-off at the cut still rejects.
    let truncated = series.to_bytes();
    series.truncate_at("20270105T090000").unwrap();
    assert_eq!(
        series.to_bytes(),
        truncated,
        "second truncate changes nothing"
    );
    let one_off = calendar(
        "BEGIN:VEVENT\r\nUID:oneoff@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\nSUMMARY:One-off\r\nEND:VEVENT\r\n",
    );
    let mut one_off = EventResource::parse(&one_off).unwrap();
    assert_eq!(
        one_off.truncate_at("20270105T090000"),
        Err(tca_core::ical::SplitError::NotSeries),
        "a true one-off still occurring at the cut is not a Series"
    );

    let series = EventResource::parse(&raw).unwrap();
    let tail = series
        .split_tail("20270105T090000", "headless-tail@tca")
        .unwrap();
    let tail = EventResource::parse(&tail).unwrap();
    let starts: Vec<_> = tail
        .occurrences(window, &zone("UTC"))
        .into_iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start,
            When::AllDay { .. } => Timestamp::MIN,
        })
        .collect();
    assert_eq!(
        starts,
        [
            ts("2027-01-05T09:00Z"),
            ts("2027-01-08T09:00Z"),
            ts("2027-01-10T09:00Z")
        ]
    );
}

#[test]
fn a_split_rejects_an_end_it_cannot_resolve_on_its_own_clock() {
    // DTSTART is UTC (resolvable) but DTEND names a zone nothing
    // defines: queueing a tail with the stale end would corrupt every
    // later Occurrence, so the Split refuses before any write.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:endzone@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND;TZID=Nowhere/Zone:20270105T100000\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:End zone\r\nEND:VEVENT\r\n",
    );
    let series = EventResource::parse(&raw).unwrap();
    assert_eq!(
        series.split_tail("20270112T090000", "endzone-tail@tca"),
        Err(tca_core::ical::SplitError::UnresolvedZone)
    );
}

#[test]
fn a_scoped_reply_edits_only_that_occurrences_override() {
    // The Primary carries one attendee; an Override carries another.
    // A Reply scoped to the Override reaches its line — and only its
    // line — while the same attendee scoped there reports gone when
    // they are not on that component.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:scoped@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Scoped\r\n\
         ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.com\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:scoped@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         RECURRENCE-ID:20270112T090000Z\r\nDTSTART:20270112T090000Z\r\nDTEND:20270112T093000Z\r\n\
         SUMMARY:Scoped\r\nATTENDEE;PARTSTAT=TENTATIVE:mailto:guest@example.com\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    series
        .try_apply(&Edit::SetPartstat {
            attendee: "mailto:guest@example.com".into(),
            partstat: "ACCEPTED".into(),
            recurrence_id: "20270112T090000Z".into(),
            resend: false,
            uid: String::new(),
        })
        .unwrap();
    let text = String::from_utf8(series.to_bytes()).unwrap();
    assert!(
        text.contains("ATTENDEE;PARTSTAT=ACCEPTED:mailto:guest@example.com"),
        "{text}"
    );
    assert!(
        text.contains("ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.com"),
        "the Primary's line is untouched: {text}"
    );

    // The Primary's attendee does not appear on that Override.
    let mut series = EventResource::parse(&raw).unwrap();
    assert_eq!(
        series.try_apply(&Edit::SetPartstat {
            attendee: "mailto:me@example.com".into(),
            partstat: "ACCEPTED".into(),
            recurrence_id: "20270112T090000Z".into(),
            resend: false,
            uid: String::new(),
        }),
        Err(tca_core::ical::EditError::AttendeeGone)
    );
    assert_eq!(series.to_bytes(), raw.as_bytes());
}

#[test]
fn a_scoped_reply_makes_the_override_when_the_occurrence_has_none() {
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:scoped@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Scoped\r\n\
         ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.com\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    series
        .try_apply(&Edit::SetPartstat {
            attendee: "mailto:me@example.com".into(),
            partstat: "DECLINED".into(),
            recurrence_id: "20270112T090000Z".into(),
            resend: false,
            uid: String::new(),
        })
        .unwrap();
    let text = String::from_utf8(series.to_bytes()).unwrap();
    assert!(
        text.contains("RECURRENCE-ID:20270112T090000Z"),
        "the answered Occurrence got its Override: {text}"
    );
    assert_eq!(
        text.matches("PARTSTAT=DECLINED").count(),
        1,
        "only the Override carries the answer: {text}"
    );
    assert_eq!(
        text.matches("PARTSTAT=NEEDS-ACTION").count(),
        1,
        "the Primary keeps its own: {text}"
    );
}

#[test]
fn a_scoped_reply_to_an_absent_attendee_creates_no_override() {
    // The attendee isn't on the Primary, so the Override a scoped Reply would
    // make has nothing to answer: it must not be committed before the check.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:atomic@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nDTEND:20270105T093000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Atomic\r\n\
         ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.com\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    assert_eq!(
        series.try_apply(&Edit::SetPartstat {
            attendee: "mailto:gone@example.com".into(),
            partstat: "ACCEPTED".into(),
            recurrence_id: "20270112T090000Z".into(),
            resend: false,
            uid: String::new(),
        }),
        Err(tca_core::ical::EditError::AttendeeGone)
    );
    assert_eq!(series.to_bytes(), raw.as_bytes());
    assert!(!series.has_override("20270112T090000Z"));
}

#[test]
fn a_scoped_reply_resolves_an_override_the_server_respelled() {
    // The Override is written in UTC while the identity is on Berlin time:
    // the raw text differs, the instant does not. The Reply must edit that
    // Override, not make a second one for the same Occurrence.
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:rewrite@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART;TZID=Europe/Berlin:20270105T090000\r\n\
         DTEND;TZID=Europe/Berlin:20270105T093000\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Rewrite\r\n\
         ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.com\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:rewrite@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         RECURRENCE-ID:20270112T080000Z\r\n\
         DTSTART;TZID=Europe/Berlin:20270112T090000\r\n\
         DTEND;TZID=Europe/Berlin:20270112T093000\r\n\
         SUMMARY:Rewrite\r\n\
         ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.com\r\nEND:VEVENT\r\n",
    );
    let mut series = EventResource::parse(&raw).unwrap();
    series
        .try_apply(&Edit::SetPartstat {
            attendee: "mailto:me@example.com".into(),
            partstat: "ACCEPTED".into(),
            recurrence_id: "20270112T090000".into(),
            resend: false,
            uid: String::new(),
        })
        .unwrap();
    let text = String::from_utf8(series.to_bytes()).unwrap();
    assert_eq!(text.matches("BEGIN:VEVENT").count(), 2, "no new Override");
    assert_eq!(text.matches("PARTSTAT=ACCEPTED").count(), 1);
    assert_eq!(text.matches("PARTSTAT=NEEDS-ACTION").count(), 1);
}

#[test]
fn a_timed_event_without_an_end_ends_when_it_starts() {
    let raw = calendar(
        "BEGIN:VEVENT\r\nUID:open@tca\r\nDTSTAMP:20270101T000000Z\r\n\
         DTSTART:20270105T090000Z\r\nSUMMARY:Open\r\nEND:VEVENT\r\n",
    );
    let event = EventResource::parse(&raw).unwrap();
    let start: jiff::Timestamp = "2027-01-05T09:00:00Z".parse().unwrap();
    assert_eq!(event.times(), Some((start.as_second(), start.as_second())));
}

#[test]
fn schedule_agent_is_read_from_a_party_line() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
        BEGIN:VEVENT\r\nUID:agent@tca\r\nDTSTAMP:20261201T000000Z\r\n\
        DTSTART:20261214T090000Z\r\nORGANIZER:mailto:chair@example.org\r\n\
        ATTENDEE;PARTSTAT=NEEDS-ACTION;SCHEDULE-AGENT=CLIENT:mailto:me@example.org\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";
    let event = EventResource::parse(raw).unwrap();
    assert_eq!(
        event.people("").attendees[0].schedule_agent.as_deref(),
        Some("CLIENT")
    );
}

// Placement (issue #34, ADR 0007): what addresses an Occurrence across the
// core ↔ UI seam and which clock its times were written on.

fn civil(at: &str) -> jiff::civil::DateTime {
    at.parse().unwrap()
}

#[test]
fn placed_series_occurrences_carry_their_identity_and_zone_clock() {
    let series = fixture("sogo-weekly-timed-series.ics");
    let window = ts("2026-12-14T00:00Z")..ts("2026-12-23T00:00Z");
    let placed = series.placed(window, &zone("America/New_York"));
    let summary: Vec<_> = placed
        .iter()
        .map(|placed| {
            (
                placed.recurrence_id.clone(),
                placed.zone.clone(),
                placed.local,
                placed.occurrence.overridden,
            )
        })
        .collect();
    let berlin = Some("Europe/Berlin".to_string());
    assert_eq!(
        summary,
        vec![
            (
                Some("20261214T090000".into()),
                berlin.clone(),
                Some((civil("2026-12-14T09:00"), civil("2026-12-14T09:30"))),
                false
            ),
            // The Override names the Occurrence it replaces on the Series'
            // clock, however its RECURRENCE-ID was written (here in UTC).
            (
                Some("20261221T090000".into()),
                berlin,
                Some((civil("2026-12-22T09:00"), civil("2026-12-22T09:30"))),
                true
            ),
        ]
    );
}

#[test]
fn a_one_off_event_has_no_recurrence_identity() {
    let event = fixture("nextcloud-invitation.ics");
    let window = ts("2026-12-15T00:00Z")..ts("2026-12-16T00:00Z");
    let placed = event.placed(window, &zone("Europe/Berlin"));
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].recurrence_id, None);
    assert_eq!(placed[0].zone.as_deref(), Some("Europe/Berlin"));
    assert_eq!(
        placed[0].local,
        Some((civil("2026-12-15T08:00"), civil("2026-12-15T08:45")))
    );
    assert!(!event.is_series());
}

#[test]
fn floating_and_all_day_occurrences_have_no_zone() {
    let window = ts("2027-01-01T00:00Z")..ts("2027-02-01T00:00Z");
    let floating = fixture("floating-lf-only.ics").placed(window, &zone("Europe/Berlin"));
    assert_eq!(floating[0].zone, None);
    assert_eq!(
        floating[0].local,
        Some((civil("2027-01-05T09:00"), civil("2027-01-05T09:45")))
    );

    let all_day = fixture("nextcloud-two-day-allday.ics");
    let window = ts("2020-01-01T00:00Z")..ts("2030-01-01T00:00Z");
    let placed = all_day.placed(window, &zone("Europe/Berlin"));
    assert!(!placed.is_empty());
    assert_eq!((placed[0].zone.clone(), placed[0].local), (None, None));
}

#[test]
fn placed_and_occurrences_agree() {
    for (path, raw) in corpus() {
        let event = EventResource::parse(raw).unwrap();
        let window = ts("2020-01-01T00:00Z")..ts("2030-01-01T00:00Z");
        let berlin = zone("Europe/Berlin");
        let placed: Vec<_> = event
            .placed(window.clone(), &berlin)
            .into_iter()
            .map(|placed| placed.occurrence)
            .collect();
        assert_eq!(
            placed,
            event.occurrences(window, &berlin),
            "{}",
            path.display()
        );
    }
}

#[test]
fn people_reads_organizer_and_attendees_with_their_scheduling_params() {
    let event = fixture("nextcloud-invitation.ics");
    let people = event.people("");
    let organizer = people.organizer.unwrap();
    assert_eq!(organizer.address, "mailto:chair1@example.de");
    assert_eq!(organizer.name.as_deref(), Some("Organizer One"));
    assert_eq!(organizer.schedule_status.as_deref(), Some("1.1"));
    assert_eq!(people.attendees.len(), 1);
    let attendee = &people.attendees[0];
    assert_eq!(attendee.address, "mailto:attendee.xx@example.org");
    assert_eq!(attendee.partstat.as_deref(), Some("ACCEPTED"));
    assert_eq!(attendee.name, None);
}

#[test]
fn a_series_knows_it_is_one() {
    assert!(fixture("sogo-weekly-timed-series.ics").is_series());
    assert!(
        fixture("sogo-weekly-timed-series.ics")
            .people("")
            .organizer
            .is_none()
    );
}

#[test]
fn an_identity_maps_to_the_recurrence_id_as_the_resource_writes_it() {
    // SOGo writes the Override's RECURRENCE-ID in UTC; the identity the
    // contract hands out is on the Series' Berlin clock.
    let series = fixture("sogo-weekly-timed-series.ics");
    assert_eq!(
        series.written_recurrence_id("20261221T090000").as_deref(),
        Some("20261221T080000Z")
    );
    // An Occurrence without an Override yet is written as its identity.
    assert_eq!(
        series.written_recurrence_id("20261214T090000").as_deref(),
        Some("20261214T090000")
    );
    assert_eq!(series.written_recurrence_id("not a date"), None);
}

#[test]
fn a_written_recurrence_id_maps_back_to_its_identity() {
    let series = fixture("sogo-weekly-timed-series.ics");
    assert_eq!(
        series.recurrence_identity("20261221T080000Z").as_deref(),
        Some("20261221T090000")
    );
    assert_eq!(
        series.recurrence_identity("20261214T090000").as_deref(),
        Some("20261214T090000")
    );
}

#[test]
fn a_resource_holding_only_an_override_names_its_people() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:one@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261221T100000Z\r\nDTSTART:20261221T100000Z\r\nDTEND:20261221T110000Z\r\n\
SUMMARY:Just this one\r\nORGANIZER:mailto:chair@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let event = EventResource::parse(raw).unwrap();
    let people = event.people("");
    assert_eq!(
        people.organizer.map(|party| party.address).as_deref(),
        Some("mailto:chair@example.org")
    );
    assert_eq!(people.attendees.len(), 1);
}

const BERLIN_ONE_OFF: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=Europe/Berlin:20261214T090000\r\n\
DTEND;TZID=Europe/Berlin:20261214T091500\r\n\
SUMMARY:Standup\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

#[test]
fn moving_an_event_rewrites_only_its_times_on_its_own_clock() {
    let mut event = EventResource::parse(BERLIN_ONE_OFF).unwrap();
    let times = (
        ts("2026-12-15T10:30Z").as_second(),
        ts("2026-12-15T11:00Z").as_second(),
    );
    event
        .try_apply(&Edit::Update(Changes {
            times: Some(times),
            location: Some("Room; 1".into()),
            ..Changes::default()
        }))
        .unwrap();
    // The new LOCATION goes after SUMMARY, so that line shows in the
    // changed window unchanged.
    assert_eq!(
        changed_lines(BERLIN_ONE_OFF.as_bytes(), &event.to_bytes()),
        (
            vec![
                "DTSTART;TZID=Europe/Berlin:20261214T090000\r\n".into(),
                "DTEND;TZID=Europe/Berlin:20261214T091500\r\n".into(),
                "SUMMARY:Standup\r\n".into(),
            ],
            vec![
                "DTSTART;TZID=Europe/Berlin:20261215T113000\r\n".into(),
                "DTEND;TZID=Europe/Berlin:20261215T120000\r\n".into(),
                "SUMMARY:Standup\r\n".into(),
                "LOCATION:Room\\; 1\r\n".into(),
            ],
        )
    );
    assert_eq!(event.times(), Some(times));
    assert_eq!(event.location("").as_deref(), Some("Room; 1"));
}

#[test]
fn an_all_day_event_refuses_new_times_and_stays_as_it_was() {
    let raw = fs::read(corpus_dirs()[0].join("nextcloud-two-day-allday.ics")).unwrap();
    let mut event = EventResource::parse(&raw).unwrap();
    let err = event
        .try_apply(&Edit::Update(Changes {
            summary: Some("Moved".into()),
            times: Some((0, 3600)),
            ..Changes::default()
        }))
        .unwrap_err();
    assert_eq!(err, EditError::NotTimed);
    assert_eq!(event.to_bytes(), raw);
}

#[test]
fn a_composed_event_is_written_in_the_display_zone_with_its_text_escaped() {
    let raw = EventResource::compose(
        "new@tca",
        ts("2026-12-14T08:00Z").as_second(),
        &Changes {
            summary: Some("Lunch, with Ana".into()),
            location: Some("Café Lotte".into()),
            times: Some((
                ts("2026-12-18T12:00Z").as_second(),
                ts("2026-12-18T13:00Z").as_second(),
            )),
            ..Changes::default()
        },
        "Europe/Berlin",
    )
    .unwrap();
    let text = String::from_utf8(raw.clone()).unwrap();
    for line in [
        "UID:new@tca\r\n",
        "DTSTAMP:20261214T080000Z\r\n",
        "DTSTART;TZID=Europe/Berlin:20261218T130000\r\n",
        "DTEND;TZID=Europe/Berlin:20261218T140000\r\n",
        "SUMMARY:Lunch\\, with Ana\r\n",
        "LOCATION:Café Lotte\r\n",
    ] {
        assert!(text.contains(line), "{line:?} in {text}");
    }
    let event = EventResource::parse(&raw).unwrap();
    assert_eq!(event.summary().as_deref(), Some("Lunch, with Ana"));
}

#[test]
fn a_resource_holding_only_an_override_reads_the_location_it_was_given() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:only@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261216T090000Z\r\nDTSTART:20261216T100000Z\r\n\
DTEND:20261216T110000Z\r\nSUMMARY:Moved\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    event
        .try_apply(&Edit::Update(Changes {
            location: Some("Room 3".into()),
            ..Changes::default()
        }))
        .unwrap();
    assert_eq!(event.location("").as_deref(), Some("Room 3"));
}

#[test]
fn categories_read_every_line_unescaped_trimmed_and_deduplicated() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:cat@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Tagged\r\n\
CATEGORIES:Work,Private\r\n\
CATEGORIES: work ,Smith\\, Jones; half\\nline,back\\\\slash,,\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";
    let event = EventResource::parse(raw).unwrap();
    assert_eq!(
        event.categories(""),
        vec![
            "Work".to_owned(),
            "Private".to_owned(),
            "Smith, Jones; half\nline".to_owned(),
            "back\\slash".to_owned(),
        ]
    );
}

#[test]
fn an_override_without_categories_falls_back_to_the_primary() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\n\
SUMMARY:Weekly\r\nCATEGORIES:Series\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\nDTEND:20261222T110000Z\r\n\
SUMMARY:Weekly\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let event = EventResource::parse(raw).unwrap();
    assert_eq!(event.categories("20261222T100000Z"), vec!["Series"]);
    let raw = raw.replace(
        "SUMMARY:Weekly\r\nEND:VEVENT\r\nEND:VCALENDAR",
        "SUMMARY:Weekly\r\nCATEGORIES:Own\r\nEND:VEVENT\r\nEND:VCALENDAR",
    );
    let event = EventResource::parse(raw).unwrap();
    assert_eq!(event.categories("20261222T100000Z"), vec!["Own"]);
    assert_eq!(event.categories(""), vec!["Series"]);
}

#[test]
fn a_categories_edit_writes_one_canonical_line_and_nothing_else() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:cat@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Tagged\r\n\
CATEGORIES:One\r\nCATEGORIES:Two\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    event
        .try_apply(&Edit::Update(Changes {
            categories: Some(vec!["Smith, Jones".into(), "Work".into()]),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert_eq!(text.matches("CATEGORIES:").count(), 1);
    assert!(
        text.contains("CATEGORIES:Smith\\, Jones,Work\r\n"),
        "{text}"
    );
    assert_eq!(event.categories(""), vec!["Smith, Jones", "Work"]);
    assert_eq!(
        text.replace(
            "CATEGORIES:Smith\\, Jones,Work\r\n",
            "CATEGORIES:One\r\nCATEGORIES:Two\r\n"
        ),
        raw
    );

    // Emptying removes every CATEGORIES line.
    event
        .try_apply(&Edit::Update(Changes {
            categories: Some(vec![]),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(!text.contains("CATEGORIES:"));
    assert_eq!(event.categories(""), Vec::<String>::new());
}

#[test]
fn an_unrelated_edit_leaves_categories_byte_for_byte() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:cat@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Tagged\r\n\
CATEGORIES:Work\r\nCATEGORIES:  Private ,Other\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    event
        .try_apply(&Edit::Update(Changes {
            summary: Some("Renamed".into()),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(text.contains("CATEGORIES:Work\r\nCATEGORIES:  Private ,Other\r\n"));
}

#[test]
fn an_all_edit_reaches_mirroring_overrides_and_spares_diverged_ones() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\n\
SUMMARY:Weekly\r\nCATEGORIES:Series\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\nDTEND:20261222T110000Z\r\n\
SUMMARY:Weekly\r\nCATEGORIES:Series\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261229T100000Z\r\nDTSTART:20261229T100000Z\r\nDTEND:20261229T110000Z\r\n\
SUMMARY:Weekly\r\nCATEGORIES:Mine\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    event
        .try_apply(&Edit::Update(Changes {
            categories: Some(vec!["All".into()]),
            ..Changes::default()
        }))
        .unwrap();
    assert_eq!(event.categories(""), vec!["All"]);
    assert_eq!(event.categories("20261222T100000Z"), vec!["All"]);
    assert_eq!(event.categories("20261229T100000Z"), vec!["Mine"]);
}

#[test]
fn clearing_an_overrides_categories_does_not_resurrect_the_series() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\n\
SUMMARY:Weekly\r\nCATEGORIES:Series\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\nDTEND:20261222T110000Z\r\n\
SUMMARY:Weekly\r\nCATEGORIES:Own\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    event
        .try_apply(&Edit::Occurrence {
            recurrence_id: "20261222T100000Z".into(),
            changes: Changes {
                categories: Some(vec![]),
                ..Changes::default()
            },
        })
        .unwrap();
    // A cleared Override stays cleared instead of inheriting again.
    assert_eq!(event.categories("20261222T100000Z"), Vec::<String>::new());
    assert_eq!(event.categories(""), vec!["Series"]);
}

#[test]
fn a_description_edit_touches_only_its_vevent_line_and_keeps_the_alarm_text() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:alarm@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Planning\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder text\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    event
        .try_apply(&Edit::Update(Changes {
            description: Some("Agenda, one; two\\three\nnext".into()),
            ..Changes::default()
        }))
        .unwrap();
    let (was, now) = changed_lines(raw.as_bytes(), &event.to_bytes());
    assert_eq!(was, Vec::<String>::new());
    assert_eq!(
        now,
        vec!["DESCRIPTION:Agenda\\, one\\; two\\\\three\\nnext\r\n".to_owned()]
    );
    // The VALARM's own DESCRIPTION is a different line, read by nobody here.
    assert!(
        String::from_utf8(event.to_bytes())
            .unwrap()
            .matches("DESCRIPTION:Reminder text\r\n")
            .count()
            == 1
    );
    assert_eq!(
        event.description("").as_deref(),
        Some("Agenda, one; two\\three\nnext")
    );

    // Emptying it removes the line and leaves the alarm's text alone.
    event
        .try_apply(&Edit::Update(Changes {
            description: Some(String::new()),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(!text.contains("DESCRIPTION:Agenda"));
    assert!(text.contains("DESCRIPTION:Reminder text\r\n"));
    assert_eq!(event.description(""), None);
}

#[test]
fn a_description_edit_on_an_override_leaves_the_primary_alone() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\n\
SUMMARY:Weekly\r\nDESCRIPTION:Shared\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\nDTEND:20261222T110000Z\r\n\
SUMMARY:Weekly\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    // An Override without its own line reads the Primary's.
    assert_eq!(
        event.description("20261222T100000Z").as_deref(),
        Some("Shared")
    );
    event
        .try_apply(&Edit::Occurrence {
            recurrence_id: "20261222T100000Z".into(),
            changes: Changes {
                description: Some("Just this".into()),
                ..Changes::default()
            },
        })
        .unwrap();
    assert_eq!(
        event.description("20261222T100000Z").as_deref(),
        Some("Just this")
    );
    assert_eq!(event.description("").as_deref(), Some("Shared"));
    // Clearing that Occurrence must not resurrect the Series' text.
    event
        .try_apply(&Edit::Occurrence {
            recurrence_id: "20261222T100000Z".into(),
            changes: Changes {
                description: Some(String::new()),
                ..Changes::default()
            },
        })
        .unwrap();
    assert_eq!(event.description("20261222T100000Z"), None);
    assert_eq!(event.description("").as_deref(), Some("Shared"));
}

#[test]
fn a_whitespace_only_description_reads_as_none_without_falling_back() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\n\
SUMMARY:Weekly\r\nDESCRIPTION:Series\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\nDTEND:20261222T110000Z\r\n\
SUMMARY:Weekly\r\nDESCRIPTION:   \r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let event = EventResource::parse(raw).unwrap();
    // A blank Override is a clear, not an invitation to inherit.
    assert_eq!(event.description("20261222T100000Z"), None);
    assert_eq!(event.description("").as_deref(), Some("Series"));
    let blank_primary =
        EventResource::parse(raw.replace("DESCRIPTION:Series", "DESCRIPTION:   ")).unwrap();
    assert_eq!(blank_primary.description(""), None);
}

#[test]
fn a_primaryless_override_does_not_inherit_a_sibling_overrides_description() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261215T100000Z\r\nDTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
SUMMARY:First\r\nDESCRIPTION:First text\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:series@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\nDTEND:20261222T110000Z\r\n\
SUMMARY:Second\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let event = EventResource::parse(raw).unwrap();
    assert_eq!(
        event.description("20261215T100000Z").as_deref(),
        Some("First text")
    );
    // No Primary: the later Override has nothing to inherit from.
    assert_eq!(event.description("20261222T100000Z"), None);
    // A whole-Event read keeps the first component's text.
    assert_eq!(event.description("").as_deref(), Some("First text"));
}

#[test]
fn a_retitled_resource_holding_only_an_override_shows_its_new_title() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:only@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261216T090000Z\r\nDTSTART:20261216T100000Z\r\n\
DTEND:20261216T110000Z\r\nSUMMARY:Moved\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let edit = Edit::Update(Changes {
        summary: Some("Renamed".into()),
        ..Changes::default()
    });
    let mut event = EventResource::parse(raw).unwrap();
    event.try_apply(&edit).unwrap();
    assert_eq!(event.summary().as_deref(), Some("Renamed"));
    // The written bytes reparse to themselves, so a read-back of the PUT
    // is byte-identical and can be settled by comparison.
    assert_canonical(&event);
}

#[test]
fn a_retained_overrides_delete_is_idempotent() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:kept@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\nSUMMARY:Kept\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:kept@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T113000Z\r\n\
DTEND:20261222T123000Z\r\nSUMMARY:Moved\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut event = EventResource::parse(raw).unwrap();
    event.exclude_occurrence("20261222T100000Z").unwrap();
    // The Override is gone and the Primary stays.
    assert_eq!(event.summary().as_deref(), Some("Kept"));
    let once = event.to_bytes();
    let text = String::from_utf8(once.clone()).unwrap();
    assert!(!text.contains("RECURRENCE-ID"), "{text}");
    assert!(!text.contains("SUMMARY:Moved"), "{text}");
    assert_canonical(&event);
    // Repeating the delete changes nothing more.
    event.exclude_occurrence("20261222T100000Z").unwrap();
    assert_eq!(event.to_bytes(), once);
}

#[test]
fn a_this_one_edit_creates_an_override_at_the_occurrences_own_times() {
    let mut event = fixture("weekly-timed-series.ics");
    event
        .try_apply(&Edit::Occurrence {
            recurrence_id: "20270126T100000".into(),
            changes: Changes {
                summary: Some("Only this".into()),
                ..Changes::default()
            },
        })
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(
        text.contains("RECURRENCE-ID;TZID=Europe/Berlin:20270126T100000\r\n"),
        "{text}"
    );
    assert!(
        text.contains("DTSTART;TZID=Europe/Berlin:20270126T100000\r\n"),
        "{text}"
    );
    assert!(text.contains("SUMMARY:Only this\r\n"), "{text}");
    // The Occurrence itself is excluded at its old time by an EXDATE in
    // the fixture and now overridden: the override wins in expansion.
    let window = ts("2027-01-25T00:00Z")..ts("2027-01-27T00:00Z");
    let shown = event.occurrences(window, &zone("Europe/Berlin"));
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].summary.as_str(), "Only this");
}

#[test]
fn excluding_an_occurrence_drops_its_override_and_adds_one_exdate() {
    let mut event = fixture("weekly-timed-series.ics");
    event.exclude_occurrence("20270112T100000").unwrap();
    event.exclude_occurrence("20270112T100000").unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(!text.contains("RECURRENCE-ID:20270112"), "{text}");
    assert_eq!(text.matches("EXDATE").count(), 2, "{text}");
    let window = ts("2027-01-10T00:00Z")..ts("2027-02-01T00:00Z");
    let starts: Vec<String> = event
        .occurrences(window, &zone("Europe/Berlin"))
        .iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start.to_string(),
            When::AllDay { .. } => "all-day".into(),
        })
        .collect();
    assert!(
        !starts.iter().any(|start| start.contains("01-12")),
        "{starts:?}"
    );
}

#[test]
fn an_all_edit_moves_the_series_and_only_unedited_overrides_follow() {
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=4\r\nSUMMARY:Weekly\r\nEXDATE:20261229T100000Z\r\n\
         END:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\n\
         DTEND:20261222T110000Z\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         RECURRENCE-ID:20270105T100000Z\r\nDTSTART:20270105T130000Z\r\n\
         DTEND:20270105T140000Z\r\nSUMMARY:Special\r\nEND:VEVENT\r\n",
    );
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    event
        .try_apply(&Edit::Update(Changes {
            summary: Some("Renamed".into()),
            times: Some((at("2026-12-15T12:00:00Z"), at("2026-12-15T13:30:00Z"))),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    // EXDATE and RECURRENCE-IDs shifted by the two hours; the mirroring
    // Override renamed and moved (with the new duration), the custom-timed
    // one renamed not, kept its own times.
    for line in [
        "DTSTART:20261215T120000Z",
        "EXDATE:20261229T120000Z",
        "RECURRENCE-ID:20261222T120000Z",
        "DTSTART:20261222T120000Z",
        "DTEND:20261222T133000Z",
        "SUMMARY:Renamed",
        "RECURRENCE-ID:20270105T120000Z",
        "DTSTART:20270105T130000Z",
        "SUMMARY:Special",
    ] {
        assert!(text.contains(line), "{line} in {text}");
    }
}

#[test]
fn an_all_shift_moves_until_rdates_and_utc_written_exdates_in_the_series_clock() {
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    // A Berlin Series 10:00 local (09:00Z), UNTIL at the third
    // Occurrence, an extra Friday RDATE, and a UTC-written EXDATE.
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART;TZID=Europe/Berlin:20261215T100000\r\nDTEND;TZID=Europe/Berlin:20261215T110000\r\n\
         RRULE:FREQ=WEEKLY;UNTIL=20261229T090000Z\r\nSUMMARY:Weekly\r\n\
         RDATE;TZID=Europe/Berlin:20261218T100000\r\nEXDATE:20261222T090000Z\r\n\
         END:VEVENT\r\n",
    );
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    event
        .try_apply(&Edit::Update(Changes {
            times: Some((at("2026-12-15T11:00:00Z"), at("2026-12-15T12:00:00Z"))),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    for line in [
        "UNTIL=20261229T110000Z",
        "RDATE;TZID=Europe/Berlin:20261218T120000",
        "EXDATE:20261222T110000Z",
    ] {
        assert!(text.contains(line), "{line} in {text}");
    }
    // The excluded Dec 22 stays excluded (now at 12:00 Berlin) and the
    // Friday RDATE occurrence exists at its shifted time.
    let window = ts("2026-12-14T00:00Z")..ts("2027-01-06T00:00Z");
    let starts: Vec<String> = event
        .occurrences(window, &zone("Europe/Berlin"))
        .iter()
        .map(|occurrence| match occurrence.when {
            When::Timed { start, .. } => start.to_string(),
            When::AllDay { .. } => "all-day".into(),
        })
        .collect();
    assert!(
        starts.iter().any(|s| s.contains("12-18T11:00")),
        "{starts:?}"
    );
    assert!(!starts.iter().any(|s| s.contains("12-22")), "{starts:?}");
}

#[test]
fn a_split_edit_at_an_rdate_moves_the_tail_by_delta_not_onto_the_rdate() {
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    // Weekly Tuesdays from Dec 15, plus Friday Dec 18 via RDATE.
    let series = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T090000Z\r\nDTEND:20261215T100000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Weekly\r\nRDATE:20261218T090000Z\r\n\
         END:VEVENT\r\n",
    );
    let tail = series.split_tail("20261218T090000", "tail@tca").unwrap();
    let mut tail = EventResource::parse(&tail).unwrap();
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    series
        .retime_tail(
            &mut tail,
            "20261218T090000",
            &Changes {
                times: Some((at("2026-12-18T10:00:00Z"), at("2026-12-18T11:00:00Z"))),
                ..Changes::default()
            },
        )
        .unwrap();
    let text = String::from_utf8(tail.to_bytes()).unwrap();
    // The rule still starts on a Tuesday (Dec 22, shifted +1h), the
    // Friday RDATE moved with it; no Friday-anchored weekly rule.
    for line in ["DTSTART:20261222T100000Z", "RDATE:20261218T100000Z"] {
        assert!(text.contains(line), "{line} in {text}");
    }
    let window = ts("2026-12-14T00:00Z")..ts("2027-01-06T00:00Z");
    let week = tail.occurrences(window, &zone("UTC"));
    assert_eq!(week.len(), 3, "{text}");
}

#[test]
fn a_split_resize_writes_day_durations_on_moved_all_day_overrides() {
    for duration in ["DURATION:P1D\r\n", ""] {
        let raw = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n\
             BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART;VALUE=DATE:20261217\r\nDURATION:P1D\r\n\
             RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Offsite\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             RECURRENCE-ID;VALUE=DATE:20261224\r\nDTSTART;VALUE=DATE:20261225\r\n\
             {duration}SUMMARY:Moved\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let series = EventResource::parse(raw).unwrap();
        let tail = series.split_tail("20261224", "tail@tca").unwrap();
        let mut tail = EventResource::parse(&tail).unwrap();
        let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
        series
            .retime_tail(
                &mut tail,
                "20261224",
                &Changes {
                    times: Some((at("2026-12-25T00:00:00Z"), at("2026-12-27T00:00:00Z"))),
                    all_day: true,
                    ..Changes::default()
                },
            )
            .unwrap();
        let text = String::from_utf8(tail.to_bytes()).unwrap();
        assert_eq!(text.matches("DURATION:P2D").count(), 2, "{text}");
        assert!(!text.contains("PT172800S"), "{text}");
    }
}

#[test]
fn a_mirrored_duration_override_in_minutes_follows_a_resize() {
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T100000Z\r\nDTEND:20261215T103000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T100000Z\r\n\
         DURATION:PT30M\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         RECURRENCE-ID:20261229T100000Z\r\nDTSTART:20261229T100000Z\r\n\
         DURATION:PT20M\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\n",
    );
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    event
        .try_apply(&Edit::Update(Changes {
            times: Some((at("2026-12-15T10:00:00Z"), at("2026-12-15T10:45:00Z"))),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(text.contains("DURATION:PT2700S"), "{text}");
    assert!(text.contains("DURATION:PT20M"), "{text}");
}

#[test]
fn a_utc_until_bound_in_the_repeated_dst_hour_shifts_as_an_instant() {
    // America/New_York falls back on 2026-11-01: 01:30 happens twice,
    // first at 05:30Z (EDT), then at 06:30Z (EST). A bound naming the
    // second pass must shift to 07:30Z for a +1h move, not collapse
    // back to the first pass.
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261001T000000Z\r\n\
         DTSTART;TZID=America/New_York:20261018T013000\r\nDTEND;TZID=America/New_York:20261018T023000\r\n\
         RRULE:FREQ=WEEKLY;UNTIL=20261101T063000Z\r\nSUMMARY:Weekly\r\n\
         END:VEVENT\r\n",
    );
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    event
        .try_apply(&Edit::Update(Changes {
            times: Some((at("2026-10-18T06:30:00Z"), at("2026-10-18T07:30:00Z"))),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(text.contains("UNTIL=20261101T073000Z"), "{text}");
}

#[test]
fn an_all_edit_that_keeps_the_start_leaves_a_utc_end_as_written() {
    // Only the end moves here, so the Series' end does not: a bound in
    // the second pass of the repeated hour stays 06:30Z rather than
    // being written back at the first pass, 05:30Z.
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:k@tca\r\nDTSTAMP:20261001T000000Z\r\n\
         DTSTART;TZID=America/New_York:20261018T013000\r\nDTEND;TZID=America/New_York:20261018T023000\r\n\
         RRULE:FREQ=WEEKLY;UNTIL=20261101T063000Z\r\nSUMMARY:Weekly\r\n\
         END:VEVENT\r\n",
    );
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    event
        .try_apply(&Edit::Update(Changes {
            times: Some((at("2026-10-18T05:30:00Z"), at("2026-10-18T07:30:00Z"))),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(text.contains("UNTIL=20261101T063000Z"), "{text}");
    assert!(!text.contains("UNTIL=20261101T053000Z"), "{text}");
}

#[test]
fn an_all_shift_across_a_clock_change_keeps_the_last_occurrence_at_a_utc_end() {
    // Berlin springs forward Sun 2027-03-28. A daily 10:00 Series from
    // Mar 27 ends on its 15th Occurrence, Apr 10 10:00 CEST (08:00Z).
    // Moved a day later, the Occurrences move by civil time to Mar 28
    // .. Apr 11, all at 10:00; the elapsed shift is an hour shorter, and
    // an end moved by it (07:00Z) drops Apr 11.
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20270301T000000Z\r\n\
         DTSTART;TZID=Europe/Berlin:20270327T100000\r\nDTEND;TZID=Europe/Berlin:20270327T110000\r\n\
         RRULE:FREQ=DAILY;UNTIL=20270410T080000Z\r\nSUMMARY:Daily\r\nEND:VEVENT\r\n",
    );
    let window = ts("2027-03-01T00:00Z")..ts("2027-05-01T00:00Z");
    assert_eq!(event.occurrences(window.clone(), &zone("UTC")).len(), 15);
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    event
        .try_apply(&Edit::Update(Changes {
            times: Some((at("2027-03-28T08:00:00Z"), at("2027-03-28T09:00:00Z"))),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(text.contains("UNTIL=20270411T080000Z"), "{text}");
    assert_eq!(event.occurrences(window, &zone("UTC")).len(), 15, "{text}");
}

#[test]
fn an_all_shift_across_a_clock_change_keeps_the_last_occurrence_at_a_local_end() {
    // The same Series with its end written in Berlin time: it moves by
    // civil time too, to 10:00 on Apr 11, not to 09:00 as elapsed
    // arithmetic gives.
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:l@tca\r\nDTSTAMP:20270301T000000Z\r\n\
         DTSTART;TZID=Europe/Berlin:20270327T100000\r\nDTEND;TZID=Europe/Berlin:20270327T110000\r\n\
         RRULE:FREQ=DAILY;UNTIL=20270410T100000\r\nSUMMARY:Daily\r\nEND:VEVENT\r\n",
    );
    let window = ts("2027-03-01T00:00Z")..ts("2027-05-01T00:00Z");
    assert_eq!(event.occurrences(window.clone(), &zone("UTC")).len(), 15);
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    event
        .try_apply(&Edit::Update(Changes {
            times: Some((at("2027-03-28T08:00:00Z"), at("2027-03-28T09:00:00Z"))),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(text.contains("UNTIL=20270411T100000"), "{text}");
    assert_eq!(event.occurrences(window, &zone("UTC")).len(), 15, "{text}");
}

#[test]
fn the_first_occurrence_of_a_zoned_series_is_its_dtstart_identity() {
    let berlin = fixture("weekly-timed-series.ics");
    assert!(berlin.is_first_occurrence(Some("20270105T100000")));
    assert!(!berlin.is_first_occurrence(Some("20270112T100000")));
    assert!(!berlin.is_first_occurrence(None));
}

#[test]
fn a_this_one_edit_refuses_an_occurrence_the_rule_no_longer_generates() {
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    // Weekly on Tuesdays from Dec 15; the Dec 29 identity is not
    // generated if the rule is now monthly (a concurrent server edit).
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
         RRULE:FREQ=MONTHLY;COUNT=3\r\nSUMMARY:Monthly\r\n\
         END:VEVENT\r\n",
    );
    let err = event
        .try_apply(&Edit::Occurrence {
            recurrence_id: "20261229T100000".into(),
            changes: Changes {
                summary: Some("Stale".into()),
                ..Changes::default()
            },
        })
        .unwrap_err();
    assert_eq!(err, EditError::OccurrenceGone);
}

/// Retitles the Occurrence `recurrence_id` of the one VEVENT `body` holds,
/// with `changes` besides. Checks that a refused edit leaves it as it was.
fn retitle_occurrence(
    body: &str,
    recurrence_id: &str,
    changes: Changes,
) -> Result<String, EditError> {
    let mut event = resource(&format!(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n{body}\
         SUMMARY:Series\r\nEND:VEVENT\r\n"
    ));
    let before = event.to_bytes();
    let edited = event.try_apply(&Edit::Occurrence {
        recurrence_id: recurrence_id.into(),
        changes: Changes {
            summary: Some("Only this".into()),
            ..changes
        },
    });
    if edited.is_err() {
        assert_eq!(event.to_bytes(), before, "a refused edit changes nothing");
    }
    edited.map(|()| String::from_utf8(event.to_bytes()).unwrap())
}

#[test]
fn a_this_one_edit_refuses_an_occurrence_that_no_longer_stands() {
    let timed = "DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n";
    // Excluded meanwhile.
    assert_eq!(
        retitle_occurrence(
            &format!("{timed}RRULE:FREQ=WEEKLY\r\nEXDATE:20261222T100000Z\r\n"),
            "20261222T100000",
            Changes::default(),
        ),
        Err(EditError::OccurrenceGone)
    );
    // The Event no longer repeats.
    assert_eq!(
        retitle_occurrence(timed, "20261215T100000", Changes::default()),
        Err(EditError::OccurrenceGone)
    );
}

#[test]
fn a_this_one_edit_refuses_times_it_cannot_place() {
    let weekly = "DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
                  RRULE:FREQ=WEEKLY\r\n";
    // All-day times for one Occurrence of a timed Series.
    let day = "2026-12-22T00:00:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .as_second();
    assert_eq!(
        retitle_occurrence(
            weekly,
            "20261222T100000",
            Changes {
                times: Some((day, day + 86_400)),
                all_day: true,
                ..Changes::default()
            },
        ),
        Err(EditError::NotTimed)
    );
    // A Series on a zone tca doesn't know.
    assert_eq!(
        retitle_occurrence(
            "DTSTART;TZID=Unknown/Zone:20261215T100000\r\n\
             DTEND;TZID=Unknown/Zone:20261215T110000\r\nRRULE:FREQ=WEEKLY\r\n",
            "20261222T100000",
            Changes::default(),
        ),
        Err(EditError::NotTimed)
    );
    // An identity that names no time.
    assert_eq!(
        retitle_occurrence(weekly, "nonsense", Changes::default()),
        Err(EditError::NotTimed)
    );
}

/// Berlin repeats 02:00 on 25 October 2026. An end in the second pass can't
/// be written on that clock, so it is written in UTC.
#[test]
fn a_this_one_edit_of_a_period_writes_an_end_its_zone_cannot_say_in_utc() {
    let text = retitle_occurrence(
        "DTSTART;TZID=Europe/Berlin:20261011T100000\r\nDURATION:PT1H\r\n\
         RRULE:FREQ=WEEKLY;COUNT=2\r\n\
         RDATE;VALUE=PERIOD:20261024T220000Z/20261025T013000Z\r\n",
        "20261025T000000",
        Changes::default(),
    )
    .unwrap();
    assert!(text.contains("\r\nDTEND:20261025T013000Z\r\n"), "{text}");
}

/// The period says when its Occurrence ends, not the Series' DURATION.
#[test]
fn a_this_one_edit_of_a_period_replaces_the_duration_with_its_end() {
    let text = retitle_occurrence(
        "DTSTART;TZID=Europe/Berlin:20261215T100000\r\nDURATION:PT1H\r\n\
         RRULE:FREQ=WEEKLY;COUNT=2\r\n\
         RDATE;VALUE=PERIOD;TZID=Europe/Berlin:20261228T100000/20261228T130000\r\n\
         EXDATE;TZID=Europe/Berlin:20261222T100000\r\n",
        "20261228T100000",
        Changes::default(),
    )
    .unwrap();
    let (_, own) = text.split_once("END:VEVENT").unwrap();
    assert!(
        own.contains("RECURRENCE-ID;TZID=Europe/Berlin:20261228T100000\r\n"),
        "{text}"
    );
    assert!(
        own.contains("DTEND;TZID=Europe/Berlin:20261228T130000\r\n"),
        "{text}"
    );
    // One Occurrence doesn't repeat: nothing of the Series' recurrence is
    // copied to it.
    for line in ["DURATION", "RRULE", "RDATE", "EXDATE"] {
        assert!(!own.contains(line), "{line} in {text}");
    }
}

#[test]
fn a_this_one_edit_reaches_a_visible_override_beside_an_exdate() {
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    // Another client left an EXDATE beside a live Override for the
    // same identity: the Override is what shows, so the edit lands
    // on it instead of being refused as gone.
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=4\r\nSUMMARY:Weekly\r\nEXDATE:20261222T100000Z\r\n\
         END:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         RECURRENCE-ID:20261222T100000Z\r\nDTSTART:20261222T120000Z\r\n\
         DTEND:20261222T130000Z\r\nSUMMARY:Moved\r\nEND:VEVENT\r\n",
    );
    event
        .try_apply(&Edit::Occurrence {
            recurrence_id: "20261222T100000".into(),
            changes: Changes {
                summary: Some("Renamed".into()),
                ..Changes::default()
            },
        })
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(text.contains("SUMMARY:Renamed"), "{text}");
    assert!(text.contains("DTSTART:20261222T120000Z"), "{text}");
}

#[test]
fn an_all_shift_moves_identities_by_civil_time_across_dst() {
    // Berlin springs forward Sun 2026-03-29: a weekly 09:00 Series
    // moved to 11:00 civil has its Mar 29 EXDATE at 11:00 Berlin
    // (09:00Z in CEST), not 12:00 Berlin as elapsed arithmetic gives.
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20260301T000000Z\r\n\
         DTSTART;TZID=Europe/Berlin:20260322T090000\r\nDTEND;TZID=Europe/Berlin:20260322T100000\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Weekly\r\nEXDATE;TZID=Europe/Berlin:20260329T090000\r\n\
         END:VEVENT\r\n",
    );
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    // Move the Primary across the transition itself: Mar 22 09:00 CET (08:00Z) to Mar 29 11:00 CEST (09:00Z) — a +7d/+2h civil shift. Elapsed arithmetic on the Mar 29 EXDATE writes 10:00 Berlin; civil writes Apr 5, 11:00.
    event
        .try_apply(&Edit::Update(Changes {
            times: Some((at("2026-03-29T09:00:00Z"), at("2026-03-29T10:00:00Z"))),
            ..Changes::default()
        }))
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(
        text.contains("EXDATE;TZID=Europe/Berlin:20260405T110000"),
        "{text}"
    );
}

#[test]
fn a_this_one_edit_on_an_rdate_period_ends_the_override_at_the_period_end() {
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T090000Z\r\nDTEND:20261215T100000Z\r\n\
         RRULE:FREQ=WEEKLY;COUNT=3\r\nSUMMARY:Weekly\r\n\
         RDATE:20261218T090000Z/20261218T093000Z\r\n\
         END:VEVENT\r\n",
    );
    event
        .try_apply(&Edit::Occurrence {
            recurrence_id: "20261218T090000".into(),
            changes: Changes {
                summary: Some("Short".into()),
                ..Changes::default()
            },
        })
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    assert!(text.contains("DTSTART:20261218T090000Z"), "{text}");
    assert!(text.contains("DTEND:20261218T093000Z"), "{text}");
    assert!(!text.contains("DTEND:20261218T100000Z"), "{text}");
}

#[test]
fn an_all_week_shift_rejects_an_ordinal_byday_rule() {
    // Monthly first-Tuesday series: moving DTSTART a week later does
    // not move February's occurrence a week later (it stays the first
    // Tuesday), so shifted identities would detach from the rule.
    let wrap = |body: &str| {
        EventResource::parse(
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
        )
        .unwrap()
    };
    let mut event = wrap(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20270105T100000Z\r\nDTEND:20270105T110000Z\r\n\
         RRULE:FREQ=MONTHLY;BYDAY=1TU;COUNT=3\r\nSUMMARY:Monthly\r\n\
         END:VEVENT\r\n",
    );
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    let err = event
        .try_apply(&Edit::Update(Changes {
            times: Some((at("2027-01-12T10:00:00Z"), at("2027-01-12T11:00:00Z"))),
            ..Changes::default()
        }))
        .unwrap_err();
    assert_eq!(err, EditError::UnsupportedRuleShift);
}

fn resource(body: &str) -> EventResource {
    EventResource::parse(
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n").as_bytes(),
    )
    .unwrap()
}

/// Moves the whole Series `body` holds to `start`..`end`.
fn move_series(body: &str, start: &str, end: &str, all_day: bool) -> Result<String, EditError> {
    let at = |text: &str| text.parse::<Timestamp>().unwrap().as_second();
    let mut event = resource(&format!(
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n{body}\
         SUMMARY:Moved\r\nEND:VEVENT\r\n"
    ));
    event.try_apply(&Edit::Update(Changes {
        times: Some((at(start), at(end))),
        all_day,
        ..Changes::default()
    }))?;
    Ok(String::from_utf8(event.to_bytes()).unwrap())
}

#[test]
fn moving_a_series_to_another_day_moves_the_weekdays_of_its_rule() {
    let moved = |rule: &str, day: &str| {
        move_series(
            &format!("DTSTART:20270105T100000Z\r\nDTEND:20270105T110000Z\r\nRRULE:{rule}\r\n"),
            &format!("{day}T10:00:00Z"),
            &format!("{day}T11:00:00Z"),
            false,
        )
    };
    // Tuesday to Wednesday: Sunday wraps to Monday, and the parts around
    // the weekdays stay.
    let text = moved("FREQ=WEEKLY;BYDAY=TU,SU;COUNT=6", "2027-01-06").unwrap();
    assert!(
        text.contains("RRULE:FREQ=WEEKLY;BYDAY=WE,MO;COUNT=6\r\n"),
        "{text}"
    );
    // Tuesday back to Monday, with the weekdays last in the rule.
    let text = moved("FREQ=WEEKLY;BYDAY=TU,MO", "2027-01-04").unwrap();
    assert!(text.contains("RRULE:FREQ=WEEKLY;BYDAY=MO,SU\r\n"), "{text}");
    // A weekday tca can't read can't be moved.
    assert_eq!(
        moved("FREQ=WEEKLY;BYDAY=XX", "2027-01-06"),
        Err(EditError::UnsupportedRuleShift)
    );
}

#[test]
fn moving_a_series_moves_the_end_of_its_rule_in_the_form_it_was_written() {
    // A UTC end on a zoned Series, with a part after it.
    let text = move_series(
        "DTSTART;TZID=Europe/Berlin:20270105T100000\r\n\
         DTEND;TZID=Europe/Berlin:20270105T110000\r\n\
         RRULE:FREQ=WEEKLY;UNTIL=20270202T090000Z;INTERVAL=2\r\n",
        "2027-01-05T10:00:00Z",
        "2027-01-05T11:00:00Z",
        false,
    )
    .unwrap();
    assert!(
        text.contains("RRULE:FREQ=WEEKLY;UNTIL=20270202T100000Z;INTERVAL=2\r\n"),
        "{text}"
    );
    // A local end on a floating Series.
    let text = move_series(
        "DTSTART:20270105T100000\r\nDTEND:20270105T110000\r\n\
         RRULE:FREQ=WEEKLY;UNTIL=20270202T100000\r\n",
        "2027-01-05T11:00:00Z",
        "2027-01-05T12:00:00Z",
        false,
    )
    .unwrap();
    assert!(
        text.contains("RRULE:FREQ=WEEKLY;UNTIL=20270202T110000\r\n"),
        "{text}"
    );
    // A date on an all-day Series.
    let text = move_series(
        "DTSTART;VALUE=DATE:20270105\r\nDTEND;VALUE=DATE:20270106\r\n\
         RRULE:FREQ=WEEKLY;UNTIL=20270202;BYDAY=TU\r\n",
        "2027-01-06T00:00:00Z",
        "2027-01-07T00:00:00Z",
        true,
    )
    .unwrap();
    assert!(
        text.contains("RRULE:FREQ=WEEKLY;UNTIL=20270203;BYDAY=WE\r\n"),
        "{text}"
    );
    // A date on a timed Series, as some clients write it.
    let text = move_series(
        "DTSTART:20270105T100000Z\r\nDTEND:20270105T110000Z\r\n\
         RRULE:FREQ=WEEKLY;UNTIL=20270202\r\n",
        "2027-01-06T10:00:00Z",
        "2027-01-06T11:00:00Z",
        false,
    )
    .unwrap();
    assert!(
        text.contains("RRULE:FREQ=WEEKLY;UNTIL=20270203\r\n"),
        "{text}"
    );
}

/// New York repeats 01:00 on 7 November 2027. The second pass can't be
/// written on that clock, so it is written in UTC on a line of its own.
#[test]
fn an_exdate_its_zone_cannot_say_after_a_move_gets_its_own_utc_line() {
    let moved = |exdates: &str| {
        move_series(
            &format!(
                "DTSTART;TZID=Europe/Berlin:20271101T060000\r\n\
                 DTEND;TZID=Europe/Berlin:20271101T063000\r\nRRULE:FREQ=DAILY\r\n\
                 EXDATE;TZID=America/New_York:{exdates}\r\n"
            ),
            "2027-11-01T07:00:00Z",
            "2027-11-01T07:30:00Z",
            false,
        )
        .unwrap()
    };
    let exdates = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| line.starts_with("EXDATE"))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(
        exdates(&moved("20271107T000000,20271109T000000")),
        [
            "EXDATE;TZID=America/New_York:20271109T020000",
            "EXDATE:20271107T060000Z",
        ]
    );
    // Nothing left on the zoned line: it goes, and only that line.
    let text = moved("20271107T000000");
    assert_eq!(exdates(&text), ["EXDATE:20271107T060000Z"]);
    assert!(text.contains("RRULE:FREQ=DAILY\r\n"), "{text}");
    assert!(text.contains("SUMMARY:Moved\r\n"), "{text}");
}

#[test]
fn a_series_text_change_reaches_the_overrides_that_repeat_the_old_text() {
    let edited = |location: &str, description: &str| {
        let mut event = resource(
            "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:20270105T100000Z\r\nDTEND:20270105T110000Z\r\nRRULE:FREQ=WEEKLY\r\n\
             LOCATION:Room 1\r\nDESCRIPTION:Old\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             RECURRENCE-ID:20270112T100000Z\r\n\
             DTSTART:20270112T120000Z\r\nDTEND:20270112T130000Z\r\n\
             LOCATION:Room 1\r\nDESCRIPTION:Old\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             RECURRENCE-ID:20270119T100000Z\r\n\
             DTSTART:20270119T120000Z\r\nDTEND:20270119T130000Z\r\n\
             LOCATION:Elsewhere\r\nDESCRIPTION:Own\r\nEND:VEVENT\r\n",
        );
        event
            .try_apply(&Edit::Update(Changes {
                location: Some(location.into()),
                description: Some(description.into()),
                ..Changes::default()
            }))
            .unwrap();
        String::from_utf8(event.to_bytes())
            .unwrap()
            .lines()
            .filter(|line| line.starts_with("LOCATION") || line.starts_with("DESCRIPTION"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        edited("Room 2", "New"),
        [
            "LOCATION:Room 2",
            "DESCRIPTION:New",
            "LOCATION:Room 2",
            "DESCRIPTION:New",
            "LOCATION:Elsewhere",
            "DESCRIPTION:Own",
        ]
    );
    // Emptied: gone from the Override too, not left behind as the old text.
    assert_eq!(edited("", ""), ["LOCATION:Elsewhere", "DESCRIPTION:Own"]);
}

#[test]
fn composing_an_all_day_event_reports_a_bad_rule() {
    let changes = Changes {
        recurrence: Some(RecurrenceChange::Set {
            rule: Recurrence {
                freq: RecurrenceFrequency::Daily,
                interval: 1,
                weekdays: None,
                end: RecurrenceEnd::Count { count: 0 },
            },
        }),
        ..Changes::default()
    };
    let err = EventResource::compose_all_day("u@tca", 0, &changes, "2026-12-14", "2026-12-15")
        .unwrap_err();
    assert!(err.to_string().contains("repeat rule"), "{err}");
}

#[test]
fn an_until_the_date_editor_cannot_reproduce_keeps_its_rule_custom() {
    let with_until = |until: &str| {
        resource(&format!(
            "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:20261214T090000Z\r\nDTEND:20261214T100000Z\r\n\
             RRULE:FREQ=DAILY;UNTIL={until}\r\nSUMMARY:Daily\r\nEND:VEVENT\r\n"
        ))
    };
    // DTSTART's own time: the editor can write it back exactly.
    let exact = with_until("20261220T090000Z");
    let view = exact.recurrence_view(None);
    assert!(view.rule.is_some());
    assert!(
        !view.summary.to_string().contains(" at "),
        "{}",
        view.summary
    );
    // One minute earlier: the editor would move the bound to 09:00 and
    // include the last Occurrence, so the rule must stay custom, and the
    // summary must say why the day alone is ambiguous.
    let lossy = with_until("20261220T085900Z");
    let view = lossy.recurrence_view(None);
    assert!(view.rule.is_none());
    assert!(
        view.summary.to_string().contains("at 08:59"),
        "{}",
        view.summary
    );
}

#[test]
fn an_until_on_an_unresolved_zone_is_refused() {
    let mut event = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART;TZID=Unknown/Zone:20261214T090000\r\n\
         DTEND;TZID=Unknown/Zone:20261214T100000\r\nSUMMARY:X\r\nEND:VEVENT\r\n",
    );
    let set = |end| Changes {
        recurrence: Some(RecurrenceChange::Set {
            rule: Recurrence {
                freq: RecurrenceFrequency::Daily,
                interval: 1,
                weekdays: None,
                end,
            },
        }),
        ..Changes::default()
    };
    // Without the zone the UNTIL would be written on the wrong clock.
    let err = event
        .try_apply(&Edit::Update(set(RecurrenceEnd::Until {
            date: "2026-12-20".into(),
        })))
        .unwrap_err();
    assert_eq!(err, EditError::NotTimed);
    // Never and Count need no zone.
    event
        .try_apply(&Edit::Update(set(RecurrenceEnd::Count { count: 3 })))
        .unwrap();
}

#[test]
fn an_override_keeps_a_period_end_written_on_its_own_rdate_line() {
    let mut event = resource(
        "BEGIN:VEVENT\r\nUID:p@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\n\
         RDATE:20261222T150000Z\r\n\
         RDATE;VALUE=PERIOD;TZID=America/New_York:20261228T100000/20261228T130000\r\n\
         SUMMARY:Periods\r\nEND:VEVENT\r\n",
    );
    event
        .try_apply(&Edit::Occurrence {
            recurrence_id: "20261228T150000".into(),
            changes: Changes::default(),
        })
        .unwrap();
    let text = String::from_utf8(event.to_bytes()).unwrap();
    // 10:00-13:00 in New York is 15:00-18:00 UTC: the end must be read on
    // its own RDATE line, not the first one's UTC clock.
    assert!(text.contains("DTSTART:20261228T150000Z"), "{text}");
    assert!(text.contains("DTEND:20261228T180000Z"), "{text}");
}

#[test]
fn a_rule_with_both_count_and_until_stays_custom_and_says_both() {
    // RFC 5545 forbids both bounds, but an imported rule can carry them:
    // the editor writes one end only, so it must not look exactly editable,
    // and the summary must not silently drop one of them.
    let event = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261214T090000Z\r\nDTEND:20261214T100000Z\r\n\
         RRULE:FREQ=DAILY;COUNT=3;UNTIL=20261220T090000Z\r\n\
         SUMMARY:Daily\r\nEND:VEVENT\r\n",
    );
    let view = event.recurrence_view(None);
    assert!(view.rule.is_none());
    assert!(
        view.summary.to_string().contains("3 times"),
        "{}",
        view.summary
    );
    assert!(
        view.summary.to_string().contains("until"),
        "{}",
        view.summary
    );
}

#[test]
fn a_repeat_reads_as_none_editable_or_custom() {
    let plain = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261214T090000Z\r\nDTEND:20261214T100000Z\r\n\
         SUMMARY:One-off\r\nEND:VEVENT\r\n",
    );
    let view = plain.recurrence_view(None);
    assert_eq!(view.kind, RecurrenceKind::None);
    assert!(view.rule.is_none());
    assert_eq!(view.summary.to_string(), "Does not repeat");
    // Still a weekday a save switched to weekly would start from.
    assert_eq!(
        view.effective_weekdays,
        Some(EffectiveWeekdays {
            all: vec![1],
            this_and_following: vec![1],
        })
    );

    // One rule the editor represents exactly, no extra dates.
    let simple = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261214T090000Z\r\nDTEND:20261214T100000Z\r\n\
         RRULE:FREQ=WEEKLY;BYDAY=MO,WE\r\nSUMMARY:Simple\r\nEND:VEVENT\r\n",
    );
    let view = simple.recurrence_view(None);
    assert_eq!(view.kind, RecurrenceKind::Editable);
    assert_eq!(view.rule.unwrap().weekdays, Some(vec![1, 3]));

    // A rule plus an extra date: readable, but not editable.
    let custom = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261214T090000Z\r\nDTEND:20261214T100000Z\r\n\
         RRULE:FREQ=WEEKLY;BYDAY=MO\r\nRDATE:20261216T090000Z\r\n\
         SUMMARY:Custom\r\nEND:VEVENT\r\n",
    );
    let view = custom.recurrence_view(None);
    assert_eq!(view.kind, RecurrenceKind::Custom);
    assert!(view.rule.is_none());
    // Its named weekdays are not trustworthy: Replace starts a fresh
    // baseline, so a weekly save would use the scope's day.
    assert_eq!(
        view.effective_weekdays,
        Some(EffectiveWeekdays {
            all: vec![1],
            this_and_following: vec![1],
        })
    );
}

#[test]
fn a_weekly_repeat_reports_the_days_each_scope_resolves_to() {
    // A Tuesday Series with a Sunday extra date: cut there, the tail starts
    // on Sunday, while "all" keeps the Primary's Tuesday.
    let event = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
         RRULE:FREQ=WEEKLY\r\nRDATE:20261220T100000Z\r\n\
         SUMMARY:Mixed\r\nEND:VEVENT\r\n",
    );
    // The extra date makes the rule custom, but a weekly save still resolves:
    // the tail re-anchors on the Sunday cut, while "all" keeps Tuesday.
    assert_eq!(
        event
            .recurrence_view(Some("20261220T100000Z"))
            .effective_weekdays,
        Some(EffectiveWeekdays {
            all: vec![2],
            this_and_following: vec![7],
        })
    );

    let event = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
         RRULE:FREQ=WEEKLY\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\n",
    );
    let view = event.recurrence_view(Some("20261222T100000Z"));
    assert_eq!(
        view.effective_weekdays,
        Some(EffectiveWeekdays {
            all: vec![2],
            this_and_following: vec![2],
        })
    );
    // A stray Override on a day the rule never generates: cutting there
    // re-anchors the tail on that day, while "all" keeps the Primary's.
    let event = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
         RRULE:FREQ=WEEKLY\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         RECURRENCE-ID:20261217T100000Z\r\nDTSTART:20261217T100000Z\r\n\
         DTEND:20261217T110000Z\r\nSUMMARY:Stray\r\nEND:VEVENT\r\n",
    );
    let view = event.recurrence_view(Some("20261217T100000Z"));
    assert_eq!(
        view.effective_weekdays,
        Some(EffectiveWeekdays {
            all: vec![2],
            this_and_following: vec![4],
        })
    );

    // An explicit list is what both scopes write.
    let event = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
         RRULE:FREQ=WEEKLY;BYDAY=TU,TH\r\nSUMMARY:Two days\r\nEND:VEVENT\r\n",
    );
    let view = event.recurrence_view(Some("20261222T100000Z"));
    assert_eq!(
        view.effective_weekdays,
        Some(EffectiveWeekdays {
            all: vec![2, 4],
            this_and_following: vec![2, 4],
        })
    );

    // A rule with no named weekdays still reports the scope's days: a save
    // switched to weekly starts from them.
    let event = resource(
        "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\n\
         RRULE:FREQ=DAILY\r\nSUMMARY:Daily\r\nEND:VEVENT\r\n",
    );
    assert_eq!(
        event.recurrence_view(None).effective_weekdays,
        Some(EffectiveWeekdays {
            all: vec![2],
            this_and_following: vec![2],
        })
    );
}

/// A Series the user organizes: every attendee parameter tca does not write
/// itself is on some line, and one Override has a list of its own.
const MEETING: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//inline//EN\r\n\
BEGIN:VEVENT\r\nUID:meeting@tca.test\r\nDTSTAMP:20270101T000000Z\r\n\
DTSTART:20270104T080000Z\r\nDTEND:20270104T090000Z\r\n\
RRULE:FREQ=DAILY;COUNT=5\r\nSEQUENCE:3\r\nSUMMARY:Sync\r\n\
ORGANIZER;CN=Me:mailto:me@example.com\r\n\
ATTENDEE;X-NUM=7;CUTYPE=INDIVIDUAL;PARTSTAT=ACCEPTED:mailto:one@example.org\r\n\
ATTENDEE;DELEGATED-TO=\"mailto:x@example.org\":mailto:two@example.org\r\n\
ATTENDEE;ROLE=CHAIR;SCHEDULE-STATUS=1.2;RSVP=TRUE:mailto:three@example.org\r\n\
LOCATION:Here\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:meeting@tca.test\r\nDTSTAMP:20270101T000000Z\r\n\
RECURRENCE-ID:20270105T080000Z\r\nDTSTART:20270105T100000Z\r\n\
DTEND:20270105T110000Z\r\nSUMMARY:Sync later\r\n\
ORGANIZER;CN=Me:mailto:me@example.com\r\n\
ATTENDEE;PARTSTAT=DECLINED:mailto:two@example.org\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";

fn unfolded(event: &EventResource) -> Vec<String> {
    String::from_utf8(event.to_bytes())
        .unwrap()
        .replace("\r\n ", "")
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The lines `edit` takes from `raw` and the ones it writes, unfolded.
fn edited(raw: &str, edit: &Edit) -> (Vec<String>, Vec<String>) {
    let mut event = EventResource::parse(raw).unwrap();
    let before = unfolded(&event);
    event.try_apply(edit).unwrap();
    assert_canonical(&event);
    let mut added = unfolded(&event);
    let mut removed = vec![];
    for line in before {
        match added.iter().position(|one| *one == line) {
            Some(at) => drop(added.remove(at)),
            None => removed.push(line),
        }
    }
    (removed, added)
}

fn attendees(changes: Vec<AttendeeChange>) -> Edit {
    Edit::Update(Changes {
        attendees: changes,
        ..Changes::default()
    })
}

#[test]
fn adding_an_attendee_leaves_every_other_line_and_the_order_alone() {
    let add = attendees(vec![AttendeeChange::Add {
        address: "new@example.org".into(),
        name: Some("Doe, \"JD\" Jane: x".into()),
        role: AttendeeRole::Optional,
    }]);
    let (removed, added) = edited(MEETING, &add);
    // The Override has no SEQUENCE yet, which counts as 0.
    assert_eq!(removed, ["SEQUENCE:3"]);
    let line = "ATTENDEE;CN=\"Doe, ^'JD^' Jane: x\";ROLE=OPT-PARTICIPANT;\
                PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:new@example.org";
    assert_eq!(added, ["SEQUENCE:4", line, line, "SEQUENCE:1"]);

    let mut event = EventResource::parse(MEETING).unwrap();
    event.try_apply(&add).unwrap();
    let people = event.people("");
    let order: Vec<_> = people.attendees.iter().map(|one| one.email()).collect();
    assert_eq!(
        order,
        [
            "one@example.org",
            "two@example.org",
            "three@example.org",
            "new@example.org"
        ]
    );
    assert_eq!(
        people.attendees[3].name.as_deref(),
        Some("Doe, \"JD\" Jane: x")
    );
}

#[test]
fn removing_an_attendee_takes_them_off_every_occurrence() {
    let (removed, added) = edited(
        MEETING,
        &attendees(vec![AttendeeChange::Remove {
            address: "Two@Example.org".into(),
        }]),
    );
    assert_eq!(
        removed,
        [
            "SEQUENCE:3",
            "ATTENDEE;DELEGATED-TO=\"mailto:x@example.org\":mailto:two@example.org",
            "ATTENDEE;PARTSTAT=DECLINED:mailto:two@example.org",
        ]
    );
    assert_eq!(added, ["SEQUENCE:4", "SEQUENCE:1"]);
}

#[test]
fn updating_an_attendee_writes_only_the_given_parameters() {
    let (removed, added) = edited(
        MEETING,
        &attendees(vec![AttendeeChange::Update {
            address: "three@example.org".into(),
            name: None,
            role: Some(AttendeeRole::Required),
        }]),
    );
    assert_eq!(
        removed,
        [
            "SEQUENCE:3",
            "ATTENDEE;ROLE=CHAIR;SCHEDULE-STATUS=1.2;RSVP=TRUE:mailto:three@example.org"
        ]
    );
    // The Override does not name them, so it is no part of the update.
    assert_eq!(
        added,
        [
            "SEQUENCE:4",
            "ATTENDEE;ROLE=REQ-PARTICIPANT;SCHEDULE-STATUS=1.2;RSVP=TRUE:mailto:three@example.org"
        ]
    );
}

#[test]
fn an_attendee_edit_of_one_occurrence_leaves_the_series_alone() {
    let (removed, added) = edited(
        MEETING,
        &Edit::Occurrence {
            recurrence_id: "20270105T080000Z".into(),
            changes: Changes {
                attendees: vec![AttendeeChange::Remove {
                    address: "two@example.org".into(),
                }],
                ..Changes::default()
            },
        },
    );
    assert_eq!(
        removed,
        ["ATTENDEE;PARTSTAT=DECLINED:mailto:two@example.org"]
    );
    assert_eq!(added, ["SEQUENCE:1"]);
}

#[test]
fn an_attendee_edit_that_already_stands_changes_nothing() {
    for change in [
        AttendeeChange::Add {
            address: "ONE@example.org".into(),
            name: Some("Other".into()),
            role: AttendeeRole::Chair,
        },
        AttendeeChange::Remove {
            address: "gone@example.org".into(),
        },
        AttendeeChange::Update {
            address: "gone@example.org".into(),
            name: Some("Gone".into()),
            role: None,
        },
    ] {
        let raw = MEETING.replacen(
            "ATTENDEE;PARTSTAT=DECLINED",
            "ATTENDEE:mailto:one@example.org\r\nATTENDEE;PARTSTAT=DECLINED",
            1,
        );
        assert_eq!(edited(&raw, &attendees(vec![change])), (vec![], vec![]));
    }
}

#[test]
fn a_busy_free_edit_writes_transp_and_reaches_only_mirroring_overrides() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//inline//EN\r\n\
BEGIN:VEVENT\r\nUID:lunch@tca.test\r\nDTSTAMP:20270101T000000Z\r\n\
DTSTART:20270104T120000Z\r\nDTEND:20270104T130000Z\r\n\
RRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Lunch\r\nTRANSP:TRANSPARENT\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:lunch@tca.test\r\nDTSTAMP:20270101T000000Z\r\n\
RECURRENCE-ID:20270105T120000Z\r\nDTSTART:20270105T120000Z\r\n\
DTEND:20270105T130000Z\r\nSUMMARY:Lunch\r\nTRANSP:TRANSPARENT\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:lunch@tca.test\r\nDTSTAMP:20270101T000000Z\r\n\
RECURRENCE-ID:20270106T120000Z\r\nDTSTART:20270106T120000Z\r\n\
DTEND:20270106T130000Z\r\nSUMMARY:Lunch\r\nTRANSP:OPAQUE\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";
    let (removed, added) = edited(
        raw,
        &Edit::Update(Changes {
            transparency: Some(EventTransparency::Busy),
            ..Changes::default()
        }),
    );
    // The Primary and the Override that mirrored it turn busy; the
    // Override that had its own busy value is left byte for byte.
    assert_eq!(removed, ["TRANSP:TRANSPARENT", "TRANSP:TRANSPARENT"]);
    assert_eq!(added, ["TRANSP:OPAQUE", "TRANSP:OPAQUE"]);

    let mut event = EventResource::parse(raw).unwrap();
    event
        .try_apply(&Edit::Update(Changes {
            transparency: Some(EventTransparency::Free),
            ..Changes::default()
        }))
        .unwrap();
    assert_eq!(event.transparency(""), EventTransparency::Free);
    assert_eq!(
        event.transparency("20270105T120000Z"),
        EventTransparency::Free
    );
    // OPAQUE reads busy now that the Series is free: the Override's own
    // choice stands.
    assert_eq!(
        event.transparency("20270106T120000Z"),
        EventTransparency::Busy
    );

    // A Primary that writes no TRANSP (implicitly busy) reaches no Override
    // that wrote its own: only a written value is mirrored, as for CLASS.
    let mut event = EventResource::parse(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:u@tca.test\r\n\
         DTSTAMP:20270101T000000Z\r\nDTSTART:20270104T120000Z\r\n\
         DTEND:20270104T130000Z\r\nRRULE:FREQ=DAILY;COUNT=2\r\nSUMMARY:Lunch\r\n\
         END:VEVENT\r\nBEGIN:VEVENT\r\nUID:u@tca.test\r\nDTSTAMP:20270101T000000Z\r\n\
         RECURRENCE-ID:20270105T120000Z\r\nDTSTART:20270105T120000Z\r\n\
         DTEND:20270105T130000Z\r\nSUMMARY:Lunch\r\nTRANSP:OPAQUE\r\n\
         END:VEVENT\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    event
        .try_apply(&Edit::Update(Changes {
            transparency: Some(EventTransparency::Free),
            ..Changes::default()
        }))
        .unwrap();
    assert_eq!(event.transparency(""), EventTransparency::Free);
    assert_eq!(
        event.transparency("20270105T120000Z"),
        EventTransparency::Busy
    );
}

#[test]
fn only_an_organizer_update_moves_the_sequence() {
    let update = |changes| Edit::Update(changes);
    let sequence = |edit: &Edit| {
        let (_, added) = edited(MEETING, edit);
        added.iter().any(|line| line.starts_with("SEQUENCE:"))
    };
    assert!(sequence(&Edit::SetSummary("Moved".into())));
    assert!(sequence(&update(Changes {
        location: Some("There".into()),
        ..Changes::default()
    })));
    // Already so: a replay of an update that landed is not another one.
    assert!(!sequence(&update(Changes {
        location: Some("Here".into()),
        ..Changes::default()
    })));
    // Nor do the user's own marks beside it make it one.
    assert!(!sequence(&update(Changes {
        location: Some("Here".into()),
        reminders: Some(vec![10]),
        categories: Some(vec!["Work".into()]),
        ..Changes::default()
    })));
    // The user's own busy/free mark is no update of the meeting either,
    // even beside a field that was sent unchanged.
    assert!(!sequence(&update(Changes {
        transparency: Some(EventTransparency::Free),
        ..Changes::default()
    })));
    assert!(!sequence(&update(Changes {
        location: Some("Here".into()),
        transparency: Some(EventTransparency::Free),
        ..Changes::default()
    })));
    // The user's own marks, and an answer.
    assert!(!sequence(&update(Changes {
        reminders: Some(vec![10]),
        categories: Some(vec!["Work".into()]),
        ..Changes::default()
    })));
    assert!(!sequence(&Edit::SetPartstat {
        attendee: "mailto:one@example.org".into(),
        partstat: "DECLINED".into(),
        recurrence_id: String::new(),
        resend: false,
        uid: String::new(),
    }));
    // An Event nobody is invited to has no one to tell.
    let private: String = MEETING
        .split_inclusive("\r\n")
        .filter(|line| !line.starts_with("ATTENDEE"))
        .collect();
    let (removed, _) = edited(&private, &Edit::SetSummary("Moved".into()));
    assert!(!removed.contains(&"SEQUENCE:3".to_owned()), "{removed:?}");

    let mut cut = EventResource::parse(MEETING).unwrap();
    cut.exclude_occurrence("20270106T080000Z").unwrap();
    assert!(unfolded(&cut).contains(&"SEQUENCE:4".to_owned()));
    cut.truncate_at("20270107T080000Z").unwrap();
    assert!(unfolded(&cut).contains(&"SEQUENCE:5".to_owned()));
}

#[test]
fn a_new_override_moves_the_sequence_only_for_a_meeting_change() {
    let sequence = |changes| {
        let mut event = EventResource::parse(MEETING).unwrap();
        event.apply_override("20270106T080000Z", &changes).unwrap();
        let mut edited = EventResource::parse(MEETING).unwrap();
        edited
            .try_apply(&Edit::Occurrence {
                recurrence_id: "20270106T080000Z".into(),
                changes,
            })
            .unwrap();
        // The Override is made either way; only its SEQUENCE differs.
        assert_eq!(unfolded(&event).len(), unfolded(&edited).len());
        unfolded(&edited)
            .into_iter()
            .filter(|line| line.starts_with("SEQUENCE:"))
            .collect::<Vec<_>>()
    };
    // The location is already so: only the user's own Reminder is new.
    let own = Changes {
        location: Some("Here".into()),
        reminders: Some(vec![10]),
        ..Changes::default()
    };
    assert_eq!(sequence(own.clone()), ["SEQUENCE:3", "SEQUENCE:3"]);
    assert_eq!(
        sequence(Changes {
            location: Some("There".into()),
            ..own
        }),
        ["SEQUENCE:3", "SEQUENCE:4"]
    );
}

#[test]
fn inviting_again_after_everyone_left_is_a_new_revision() {
    let emptied: String = MEETING
        .split_inclusive("\r\n")
        .filter(|line| !line.starts_with("ATTENDEE"))
        .collect();
    let invite = Edit::Update(Changes {
        attendees: vec![AttendeeChange::Add {
            address: "mailto:new@example.org".into(),
            name: None,
            role: AttendeeRole::Required,
        }],
        ..Changes::default()
    });
    let (_, added) = edited(&emptied, &invite);
    assert!(added.contains(&"SEQUENCE:4".to_owned()), "{added:?}");
}

#[test]
fn the_first_attendee_makes_the_user_the_organizer() {
    let raw = MEETING
        .split_inclusive("\r\n")
        .filter(|line| !line.starts_with("ATTENDEE") && !line.starts_with("ORGANIZER"))
        .collect::<String>();
    let mut event = EventResource::parse(&raw).unwrap();
    let me = ["mailto:me@example.com".to_owned()];
    event
        .try_apply(&Edit::Update(Changes {
            organizer: Some(me[0].clone()),
            attendees: vec![AttendeeChange::Add {
                address: "one@example.org".into(),
                name: None,
                role: AttendeeRole::Required,
            }],
            ..Changes::default()
        }))
        .unwrap();
    assert!(event.organizer_with_attendees());
    assert!(!event.organized_by_another(&me));
    // Nobody was told before, so this is the first version they get.
    assert!(unfolded(&event).contains(&"SEQUENCE:3".to_owned()));
}

#[test]
fn every_corpus_invitation_takes_an_attendee_without_touching_the_rest() {
    let mut meetings = 0;
    for (path, raw) in corpus() {
        if !EventResource::parse(raw.clone())
            .unwrap()
            .organizer_with_attendees()
        {
            continue;
        }
        meetings += 1;
        let (removed, added) = edited(
            &raw,
            &attendees(vec![AttendeeChange::Add {
                address: "new@example.org".into(),
                name: None,
                role: AttendeeRole::Required,
            }]),
        );
        assert!(
            removed.iter().all(|line| line.starts_with("SEQUENCE:")),
            "{}: {removed:?}",
            path.display()
        );
        assert!(
            added
                .iter()
                .all(|line| line.starts_with("SEQUENCE:") || line.contains("new@example.org")),
            "{}: {added:?}",
            path.display()
        );
    }
    assert!(meetings >= 3, "invitations went missing: {meetings}");
}

#[test]
fn a_split_meeting_invites_everyone_anew() {
    let raw = MEETING.replacen(
        "LOCATION:Here",
        "ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.com\r\nLOCATION:Here",
        1,
    );
    let event = EventResource::parse(&raw).unwrap();
    let tail = event
        .split_tail("20270106T080000Z", "tail@tca.test")
        .unwrap();
    let tail = EventResource::parse(&tail).unwrap();
    let people = tail.people("");
    let answers: Vec<_> = people
        .attendees
        .iter()
        .map(|one| (one.email(), one.partstat.as_deref(), &one.schedule_status))
        .collect();
    assert_eq!(
        answers,
        [
            ("one@example.org".to_owned(), Some("NEEDS-ACTION"), &None),
            ("two@example.org".to_owned(), None, &None),
            ("three@example.org".to_owned(), None, &None),
            ("me@example.com".to_owned(), Some("ACCEPTED"), &None),
        ]
    );
}

#[test]
fn an_edit_that_changes_nothing_about_an_occurrence_makes_no_override() {
    let edit = |changes| Edit::Occurrence {
        recurrence_id: "20270106T080000Z".into(),
        changes,
    };
    let stands = Changes {
        location: Some("Here".into()),
        attendees: vec![
            AttendeeChange::Add {
                address: "one@example.org".into(),
                name: None,
                role: AttendeeRole::Required,
            },
            AttendeeChange::Remove {
                address: "gone@example.org".into(),
            },
        ],
        ..Changes::default()
    };
    assert_eq!(edited(MEETING, &edit(stands.clone())), (vec![], vec![]));
    // One real change among them still makes it.
    let (_, added) = edited(
        MEETING,
        &edit(Changes {
            summary: Some("Elsewhere".into()),
            ..stands
        }),
    );
    assert!(added.iter().any(|line| line.starts_with("RECURRENCE-ID")));
}

#[test]
fn an_attendee_update_that_already_stands_keeps_the_line_as_written() {
    let raw = MEETING.replace("ATTENDEE;ROLE=CHAIR", "ATTENDEE;CN=\"Three\";ROLE=chair");
    let update = attendees(vec![AttendeeChange::Update {
        address: "three@example.org".into(),
        name: Some("Three".into()),
        role: Some(AttendeeRole::Chair),
    }]);
    assert_eq!(edited(&raw, &update), (vec![], vec![]));
}
