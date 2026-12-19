// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Manual benchmark for Reminder resolution (#328, user story 29): the
//! work due Reminders cost must not grow with the Events stored around
//! them.
//!
//! Run it by hand, in release mode:
//!
//! ```text
//! cargo bench -p tca-core --bench reminder_projection
//! ```
//!
//! It is not a CI gate: absolute timings are machine-dependent. What it
//! checks is the shape: a ~10,000-Event store must resolve due Reminders in
//! about the time a 1,000-Event one does, because the extra Events carry no
//! alarms. The final assertion is deliberately generous; the printed table
//! is the point.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use jiff::{Timestamp, tz::TimeZone};
use tca_core::{
    contract,
    store::{NewAccount, Store},
};

fn main() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let now = Timestamp::now();
    let windows = [
        (
            "tick",
            (
                now,
                now.checked_add(jiff::SignedDuration::from_secs(15))
                    .unwrap(),
            ),
        ),
        (
            "catch-up",
            (
                now.checked_sub(jiff::SignedDuration::from_secs(365 * 86_400))
                    .unwrap(),
                now,
            ),
        ),
    ];
    println!(
        "{:>8} {:>10} {:>12} {:>12}",
        "events", "window", "cold", "warm"
    );
    for plain in [1_000usize, 10_000] {
        for (name, window) in windows {
            // A fresh store per row: the projection is shared by both
            // windows, so a warm one would hide the catch-up's first build.
            let path = dir.path().join(format!("store-{plain}-{name}.db"));
            let store = synthetic_store(&path, plain);
            println!(
                "{plain:>8} {name:>10} {:>12} {:>12}",
                show(build(&store, window)),
                show(resolve(&store, window))
            );
        }
    }
    for (name, window) in windows {
        let small = warm_at(dir.path(), 1_000, name, window);
        let large = warm_at(dir.path(), 10_000, name, window);
        let ratio = large.as_secs_f64() / small.as_secs_f64().max(f64::MIN_POSITIVE);
        println!("warm {name} scaling, 10x Events: {ratio:.2}x (flat is ~1x)");
        assert!(
            ratio < 5.0,
            "{name} resolution grew with non-Reminder Events: {ratio:.2}x"
        );
    }
}

/// The warm resolution of a store built for `plain` Events, reopening the one
/// the table above already built.
fn warm_at(
    dir: &std::path::Path,
    plain: usize,
    name: &str,
    window: (Timestamp, Timestamp),
) -> Duration {
    let store = Store::open(&dir.join(format!("store-{plain}-{name}.db"))).expect("the store");
    resolve(&store, window)
}

fn show(at: Duration) -> String {
    format!("{:.2} ms", at.as_secs_f64() * 1_000.0)
}

/// Fills the projection (bounded per read), timing the whole first build.
fn build(store: &Store, window: (Timestamp, Timestamp)) -> Duration {
    let started = Instant::now();
    loop {
        match store
            .reminder_projection(window.0, window.1, &TimeZone::UTC)
            .expect("the store answers")
        {
            Some(_) => break,
            None => continue,
        }
    }
    started.elapsed()
}

/// One due-Reminder resolution through the contract, on a warm projection.
fn resolve(store: &Store, window: (Timestamp, Timestamp)) -> Duration {
    let from = window.0.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let to = window.1.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let started = Instant::now();
    let found = contract::get_due_reminders(store, &from, &to, "UTC").expect("due Reminders");
    let at = started.elapsed();
    std::hint::black_box(found);
    at
}

/// A store of `plain` Events, most without alarms, plus the shapes that do
/// carry them: daily and weekly Series with Overrides, and Floating and
/// All-day Events.
fn synthetic_store(path: &Path, plain: usize) -> Store {
    let store = Store::open(path).expect("the store opens");
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "bench".into(),
            email_address: "bench@example.org".into(),
        })
        .expect("an account");
    let cal = store
        .add_calendar(account, "/dav/calendars/bench/work/", "Work")
        .expect("a calendar");
    let now = Timestamp::now();
    let stamp = |at: Timestamp| at.strftime("%Y%m%dT%H%M%SZ").to_string();
    let record = |href: String, raw: String| {
        store
            .record_server_copy(cal, &href, None, raw.as_bytes())
            .expect("a stored Event");
    };

    for index in 0..plain {
        let start = now
            .checked_sub(jiff::SignedDuration::from_secs(
                (index as i64 % 300) * 86_400 + 3_600,
            ))
            .unwrap();
        record(
            format!("/dav/calendars/bench/work/plain-{index}.ics"),
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//bench//EN\r\n\
BEGIN:VEVENT\r\nUID:plain-{index}@bench\r\nDTSTAMP:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Plain {index}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
                stamp(now),
                stamp(start),
                stamp(
                    start
                        .checked_add(jiff::SignedDuration::from_secs(1800))
                        .unwrap()
                ),
            ),
        );
    }

    // A daily Series with an alarm: a year of firings for the catch-up.
    let daily = now
        .checked_sub(jiff::SignedDuration::from_secs(365 * 86_400))
        .unwrap();
    record(
        "/dav/calendars/bench/work/daily.ics".into(),
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//bench//EN\r\n\
BEGIN:VEVENT\r\nUID:daily@bench\r\nDTSTAMP:{}\r\nDTSTART:{}\r\nDTEND:{}\r\n\
RRULE:FREQ=DAILY\r\nSUMMARY:Daily\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(now),
            stamp(daily),
            stamp(
                daily
                    .checked_add(jiff::SignedDuration::from_secs(1800))
                    .unwrap()
            ),
        ),
    );

    // A weekly Series with an Override moving one Occurrence.
    let weekly = now
        .checked_sub(jiff::SignedDuration::from_secs(50 * 7 * 86_400))
        .unwrap();
    let moved = weekly
        .checked_add(jiff::SignedDuration::from_secs(7 * 86_400 + 3_600))
        .unwrap();
    record(
        "/dav/calendars/bench/work/weekly.ics".into(),
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//bench//EN\r\n\
BEGIN:VEVENT\r\nUID:weekly@bench\r\nDTSTAMP:{}\r\nDTSTART:{}\r\nDTEND:{}\r\n\
RRULE:FREQ=WEEKLY;COUNT=60\r\nSUMMARY:Weekly\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:weekly@bench\r\nDTSTAMP:{}\r\nRECURRENCE-ID:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Weekly (moved)\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(now),
            stamp(weekly),
            stamp(
                weekly
                    .checked_add(jiff::SignedDuration::from_secs(1800))
                    .unwrap()
            ),
            stamp(now),
            stamp(
                weekly
                    .checked_add(jiff::SignedDuration::from_secs(7 * 86_400))
                    .unwrap()
            ),
            stamp(moved),
            stamp(
                moved
                    .checked_add(jiff::SignedDuration::from_secs(1800))
                    .unwrap()
            ),
        ),
    );

    // A Floating Event and an All-day Event, each with an alarm: their
    // firings are wall-clock rows, resolved at query time.
    let day = TimeZone::UTC.to_datetime(now).date();
    record(
        "/dav/calendars/bench/work/floating.ics".into(),
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//bench//EN\r\n\
BEGIN:VEVENT\r\nUID:floating@bench\r\nDTSTAMP:{}\r\nDTSTART:{}T100000\r\n\
DTEND:{}T110000\r\nSUMMARY:Floating\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(now),
            day.strftime("%Y%m%d"),
            day.strftime("%Y%m%d"),
        ),
    );
    record(
        "/dav/calendars/bench/work/allday.ics".into(),
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//bench//EN\r\n\
BEGIN:VEVENT\r\nUID:allday@bench\r\nDTSTAMP:{}\r\nDTSTART;VALUE=DATE:{}\r\n\
DTEND;VALUE=DATE:{}\r\nSUMMARY:Offsite\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(now),
            day.strftime("%Y%m%d"),
            day.tomorrow().unwrap().strftime("%Y%m%d"),
        ),
    );

    store
}
