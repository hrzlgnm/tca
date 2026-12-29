// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! What the desktop notifications say: Reminders, and an organizer's changes
//! to Invitations. The core plans them and hands over what they tell.

use jiff::{
    Timestamp,
    civil::{Date, DateTime},
    tz::TimeZone,
};
use tca_core::{
    contract::{Moment, ReminderView},
    ical::{
        InvalidDates, RepeatClock, RepeatParts, RepeatRule, RepeatSummary, RepeatUnit, RepeatUntil,
        RepeatWeekday,
    },
    invitation_changes::{ChangedPart, InvitationChange, InvitationNotice, TimeSpan},
    reminders::Notification,
};

use super::Language;

/// The words of one notification.
#[derive(Debug, PartialEq, Eq)]
pub struct Text {
    pub title: String,
    pub body: String,
}

impl Language {
    /// One Reminder as its Event, or how many a summary covers.
    pub fn reminder(self, notification: &Notification, zone: &str, now: Timestamp) -> Text {
        match notification.reminders.as_slice() {
            [reminder] if !notification.summary => Text {
                title: reminder.title.clone(),
                body: self.reminder_body(reminder, zone, now),
            },
            reminders => Text {
                title: format!(
                    "{} {}",
                    reminders.len(),
                    self.pick("Reminders", "Erinnerungen")
                ),
                body: self
                    .pick("Open to list them", "Öffnen, um sie anzuzeigen")
                    .to_owned(),
            },
        }
    }

    fn reminder_body(self, reminder: &ReminderView, zone: &str, now: Timestamp) -> String {
        let mut parts = Vec::new();
        if let (Some(start), Some(end)) = (&reminder.start_at, &reminder.end_at) {
            if let Ok(start) = start.parse() {
                parts.push(self.relative_start(start, now));
            }
            parts.push(format!(
                "{}–{}",
                display_time(start, zone),
                display_time(end, zone)
            ));
        }
        parts.extend(reminder.location.clone());
        parts.join(" · ")
    }

    fn relative_start(self, start: Timestamp, now: Timestamp) -> String {
        let seconds = start.as_second() - now.as_second();
        if seconds > 0 {
            format!("in {} {}", (seconds + 59) / 60, self.pick("min", "Min."))
        } else if seconds == 0 {
            self.pick("starting now", "beginnt jetzt").to_owned()
        } else if seconds > -60 {
            self.pick("started just now", "hat gerade begonnen")
                .to_owned()
        } else {
            let minutes = -seconds / 60;
            match self {
                Self::English => format!("started {minutes} min ago"),
                Self::German => format!("hat vor {minutes} Min. begonnen"),
            }
        }
    }

    /// An organizer's changes to an Invitation, one per line.
    pub fn invitation(self, notice: &InvitationNotice) -> Text {
        Text {
            title: notice
                .title
                .clone()
                .unwrap_or_else(|| self.pick("Invitation", "Einladung").to_owned()),
            body: notice
                .changes
                .iter()
                .flat_map(|change| self.change_lines(change))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    fn change_lines(self, change: &InvitationChange) -> Vec<String> {
        let subject = match change.part {
            ChangedPart::Event => String::new(),
            ChangedPart::Series => self.pick("Series: ", "Serie: ").to_owned(),
            ChangedPart::Occurrence => format!(
                "{} {}: ",
                self.pick("Occurrence of", "Vorkommen am"),
                self.moment_day(&change.before.start)
            ),
        };
        let line = |what: &str, to: String, from: String| {
            format!(
                "{subject}{what}: {to} ({} {from})",
                self.pick("was", "bisher")
            )
        };
        let place = |place: &Option<String>| {
            place
                .clone()
                .unwrap_or_else(|| self.pick("no place", "kein Ort").to_owned())
        };
        [
            change.time.as_ref().map(|time| {
                line(
                    self.pick("New time", "Neue Zeit"),
                    self.span(&time.to),
                    self.span(&time.from),
                )
            }),
            change.location.as_ref().map(|location| {
                line(
                    self.pick("New place", "Neuer Ort"),
                    place(&location.to),
                    place(&location.from),
                )
            }),
            change.repeat.as_ref().map(|repeat| {
                line(
                    self.pick("New repeat", "Neue Wiederholung"),
                    self.repeat(&repeat.to),
                    self.repeat(&repeat.from),
                )
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn span(self, span: &TimeSpan) -> String {
        match (&span.start, &span.end) {
            (Moment::Timed(start), Moment::Timed(end)) => {
                let (start_day, start) = split_wall(&start.local);
                let (end_day, end) = split_wall(&end.local);
                let from = format!("{}, {start}", self.day(start_day));
                if start_day == end_day {
                    format!("{from}–{end}")
                } else {
                    format!("{from} – {}, {end}", self.day(end_day))
                }
            }
            (start, end) => {
                let start = iso_day(start);
                // An All-day end is exclusive.
                let last = iso_day(end)
                    .parse::<Date>()
                    .and_then(|end| end.yesterday())
                    .map_or_else(|_| start.to_owned(), |last| last.to_string());
                if last.as_str() > start {
                    format!("{} – {}", self.day(start), self.day(&last))
                } else {
                    self.day(start)
                }
            }
        }
    }

    fn moment_day(self, moment: &Moment) -> String {
        self.day(iso_day(moment))
    }

    /// A `YYYY-MM-DD`, or the text itself should it be none.
    fn day(self, day: &str) -> String {
        day.parse()
            .map_or_else(|_| day.to_owned(), |day| self.day_text(day))
    }

    fn day_text(self, day: Date) -> String {
        match self {
            Self::English => day.strftime("%a %-d %b %Y").to_string(),
            Self::German => format!(
                "{}, {}",
                german_weekday(day.weekday().to_monday_one_offset().unsigned_abs(), true),
                german_date(day)
            ),
        }
    }

    /// How an Event repeats. The core has the English; the German is the
    /// window's (`src/i18n/messages/calendar.ts`).
    fn repeat(self, summary: &RepeatSummary) -> String {
        match self {
            Self::English => summary.to_string(),
            Self::German => german_repeat(summary),
        }
    }
}

/// The `YYYY-MM-DD` a moment lies on.
fn iso_day(moment: &Moment) -> &str {
    match moment {
        Moment::Timed(at) => split_wall(&at.local).0,
        Moment::Date(day) => day,
    }
}

/// The date and `HH:MM` of a `YYYY-MM-DDTHH:MM:SS`.
fn split_wall(local: &str) -> (&str, &str) {
    let (day, time) = local.split_once('T').unwrap_or((local, ""));
    (day, time.get(..5).unwrap_or(time))
}

fn display_time(text: &str, zone: &str) -> String {
    text.parse::<Timestamp>()
        .ok()
        .zip(TimeZone::get(zone).ok())
        .map(|(at, zone)| {
            DateTime::from(at.to_zoned_datetime(zone))
                .strftime("%H:%M")
                .to_string()
        })
        .unwrap_or_else(|| text.get(11..16).unwrap_or(text).to_owned())
}

// Only German words and the tests follow; typos.toml skips them.
// typos: German from here

fn german_repeat(summary: &RepeatSummary) -> String {
    let mut parts = vec![if !summary.repeats {
        "Keine Wiederholung".to_owned()
    } else if summary.rules.is_empty() {
        "Keine Wiederholungsregel".to_owned()
    } else {
        joined(&summary.rules, "; ", |rule| match rule {
            RepeatRule::Parts(parts) => german_rule(parts),
            RepeatRule::Unreadable { raw } => format!("Benutzerdefinierte Wiederholung ({raw})"),
        })
    }];
    match summary.extra_dates {
        0 => {}
        1 => parts.push("plus 1 Zusatztermin".to_owned()),
        dates => parts.push(format!("plus {dates} Zusatztermine")),
    }
    if summary.excluded_dates > 0 {
        parts.push(format!("{} ausgenommen", summary.excluded_dates));
    }
    parts.extend(summary.clock.as_ref().map(|clock| match clock {
        RepeatClock::Utc => "UTC".to_owned(),
        RepeatClock::Local => "Ortszeit".to_owned(),
        RepeatClock::Zone { name } => format!("Zeitzone {name}"),
    }));
    parts.join(", ")
}

fn german_rule(rule: &RepeatParts) -> String {
    let (single, plural) = match rule.unit {
        RepeatUnit::Second => ("Jede Sekunde", "Sekunden"),
        RepeatUnit::Minute => ("Jede Minute", "Minuten"),
        RepeatUnit::Hour => ("Jede Stunde", "Stunden"),
        RepeatUnit::Day => ("Täglich", "Tage"),
        RepeatUnit::Week => ("Wöchentlich", "Wochen"),
        RepeatUnit::Month => ("Monatlich", "Monate"),
        RepeatUnit::Year => ("Jährlich", "Jahre"),
    };
    let every = match rule.interval {
        1 => single.to_owned(),
        interval => format!("Alle {interval} {plural}"),
    };
    let mut parts = vec![every + &german_days(rule)];
    parts.extend(german_qualifiers(rule));
    parts.extend(rule.count.map(|count| format!("{count}-mal")));
    parts.extend(rule.until.as_ref().map(german_until));
    parts.join(", ")
}

/// The weekdays, days of the month and months a rule names.
fn german_days(rule: &RepeatParts) -> String {
    let mut text = String::new();
    if !rule.weekdays.is_empty() {
        let days = joined(&rule.weekdays, ", ", |day: &RepeatWeekday| {
            match day.ordinal {
                None => german_weekday(day.weekday, true).to_owned(),
                Some(ordinal) => format!(
                    "{} {}",
                    german_ordinal(ordinal),
                    german_weekday(day.weekday, false)
                ),
            }
        });
        text.push_str(&format!(" am {days}"));
    }
    if !rule.month_days.is_empty() {
        let days = joined(&rule.month_days, ", ", |&day| match day {
            day if day < 0 => format!("{} Tag", german_ordinal(day.into())),
            day => format!("{day}."),
        });
        text.push_str(&format!(" am {days}"));
    }
    if !rule.months.is_empty() {
        let months = joined(&rule.months, ", ", |month| {
            let leap = if month.leap { " (Schaltmonat)" } else { "" };
            format!("{}{leap}", german_month(month.number).0)
        });
        text.push_str(&format!(" im {months}"));
    }
    text
}

/// What a rule says besides its days, months and end.
fn german_qualifiers(rule: &RepeatParts) -> Vec<String> {
    let mut parts = Vec::new();
    parts.extend(numbers("Stunden", &rule.hours));
    parts.extend(numbers("Minuten", &rule.minutes));
    parts.extend(numbers("Sekunden", &rule.seconds));
    parts.extend(numbers("Tage des Jahres", &rule.year_days));
    parts.extend(numbers("Wochen", &rule.weeks));
    parts.extend(numbers("Position", &rule.positions));
    parts.extend(
        rule.scale
            .as_ref()
            .map(|scale| format!("im Kalendersystem {scale}")),
    );
    parts.extend(
        rule.week_start
            .map(|day| format!("Wochenbeginn {}", german_weekday(day, false))),
    );
    parts.extend(rule.invalid_dates.map(|to| {
        match to {
            InvalidDates::Backward => "ungültiges Datum wird vorgezogen",
            InvalidDates::Forward => "ungültiges Datum wird nach hinten verschoben",
        }
        .to_owned()
    }));
    parts
}

fn german_until(until: &RepeatUntil) -> String {
    let date = until
        .date
        .parse()
        .map_or_else(|_| until.date.clone(), german_date);
    match &until.time {
        Some(time) => format!("bis {date} um {time}"),
        None => format!("bis {date}"),
    }
}

fn joined<T>(items: &[T], separator: &str, word: impl Fn(&T) -> String) -> String {
    items.iter().map(word).collect::<Vec<_>>().join(separator)
}

fn numbers<T: ToString>(what: &str, values: &[T]) -> Option<String> {
    (!values.is_empty()).then(|| format!("{what} {}", joined(values, ", ", T::to_string)))
}

/// `3.`; counted from the end, as after “am”: `letzten`, `2.-letzten`.
fn german_ordinal(ordinal: i16) -> String {
    match ordinal {
        -1 => "letzten".to_owned(),
        ordinal if ordinal < 0 => format!("{}.-letzten", ordinal.unsigned_abs()),
        ordinal => format!("{ordinal}."),
    }
}

/// `31. Dez. 2026`
fn german_date(day: Date) -> String {
    format!(
        "{}. {} {}",
        day.day(),
        german_month(day.month().unsigned_abs()).1,
        day.year()
    )
}

/// The name of an ISO weekday.
fn german_weekday(iso: u8, short: bool) -> &'static str {
    const NAMES: [&str; 7] = [
        "Montag",
        "Dienstag",
        "Mittwoch",
        "Donnerstag",
        "Freitag",
        "Samstag",
        "Sonntag",
    ];
    let name = NAMES[usize::from(iso).saturating_sub(1) % 7];
    if short { &name[..2] } else { name }
}

/// A month's name, and its short form as the window's dates have it.
fn german_month(number: u8) -> (&'static str, &'static str) {
    const NAMES: [(&str, &str); 12] = [
        ("Januar", "Jan."),
        ("Februar", "Feb."),
        ("März", "März"),
        ("April", "Apr."),
        ("Mai", "Mai"),
        ("Juni", "Juni"),
        ("Juli", "Juli"),
        ("August", "Aug."),
        ("September", "Sept."),
        ("Oktober", "Okt."),
        ("November", "Nov."),
        ("Dezember", "Dez."),
    ];
    NAMES[usize::from(number).saturating_sub(1) % 12]
}

#[cfg(test)]
mod tests {
    use tca_core::{
        contract::{OccurrenceId, ZonedTime},
        ical::RepeatMonth,
        invitation_changes::{PlaceChange, RepeatChange, TimeChange},
    };

    use super::*;
    use Language::{English, German};

    fn timed(start: &str, end: &str) -> TimeSpan {
        let at = |local: &str| {
            Moment::Timed(ZonedTime {
                local: format!("{local}:00"),
                zone_id: Some("Europe/Berlin".into()),
                instant_utc: format!("{local}:00Z"),
            })
        };
        TimeSpan {
            start: at(start),
            end: at(end),
        }
    }

    fn all_day(start: &str, end: &str) -> TimeSpan {
        TimeSpan {
            start: Moment::Date(start.into()),
            end: Moment::Date(end.into()),
        }
    }

    fn change(part: ChangedPart) -> InvitationChange {
        InvitationChange {
            part,
            recurrence_id: None,
            before: timed("2026-12-23T10:00", "2026-12-23T11:00"),
            time: None,
            location: None,
            repeat: None,
        }
    }

    fn text(language: Language, title: Option<&str>, changes: &[InvitationChange]) -> Text {
        language.invitation(&InvitationNotice {
            id: OccurrenceId {
                calendar_id: 1,
                uid: "a".into(),
                recurrence_id: None,
            },
            title: title.map(Into::into),
            changes: changes.to_vec(),
        })
    }

    fn told(changes: &[InvitationChange]) -> [String; 2] {
        [English, German].map(|language| text(language, None, changes).body)
    }

    fn weekly(weekdays: &[u8]) -> RepeatParts {
        RepeatParts {
            unit: RepeatUnit::Week,
            interval: 1,
            weekdays: weekdays
                .iter()
                .map(|&weekday| RepeatWeekday {
                    weekday,
                    ordinal: None,
                })
                .collect(),
            month_days: vec![],
            months: vec![],
            hours: vec![],
            minutes: vec![],
            seconds: vec![],
            year_days: vec![],
            weeks: vec![],
            positions: vec![],
            scale: None,
            week_start: None,
            invalid_dates: None,
            count: None,
            until: None,
        }
    }

    fn by(rule: RepeatParts) -> RepeatSummary {
        RepeatSummary {
            repeats: true,
            rules: vec![RepeatRule::Parts(Box::new(rule))],
            ..RepeatSummary::default()
        }
    }

    #[test]
    fn a_new_time_and_place_are_told_a_line_each() {
        let moved = InvitationChange {
            time: Some(TimeChange {
                from: timed("2026-12-16T15:00", "2026-12-16T16:00"),
                to: timed("2026-12-23T23:00", "2026-12-24T01:00"),
            }),
            location: Some(PlaceChange {
                from: None,
                to: Some("Room 2".into()),
            }),
            ..change(ChangedPart::Event)
        };
        assert_eq!(
            told(&[moved]),
            [
                "New time: Wed 23 Dec 2026, 23:00 – Thu 24 Dec 2026, 01:00 \
                 (was Wed 16 Dec 2026, 15:00–16:00)\n\
                 New place: Room 2 (was no place)",
                "Neue Zeit: Mi, 23. Dez. 2026, 23:00 – Do, 24. Dez. 2026, 01:00 \
                 (bisher Mi, 16. Dez. 2026, 15:00–16:00)\n\
                 Neuer Ort: Room 2 (bisher kein Ort)",
            ]
        );
    }

    #[test]
    fn an_all_day_span_names_its_last_day() {
        let moved = InvitationChange {
            time: Some(TimeChange {
                from: all_day("2026-12-16", "2026-12-17"),
                to: all_day("2026-12-31", "2027-01-02"),
            }),
            ..change(ChangedPart::Event)
        };
        assert_eq!(
            told(&[moved]),
            [
                "New time: Thu 31 Dec 2026 – Fri 1 Jan 2027 (was Wed 16 Dec 2026)",
                "Neue Zeit: Do, 31. Dez. 2026 – Fr, 1. Jan. 2027 (bisher Mi, 16. Dez. 2026)",
            ]
        );
    }

    /// Some servers end a one-day Event on the day it starts.
    #[test]
    fn an_all_day_span_never_ends_before_it_starts() {
        let day = "2026-12-16";
        assert_eq!(English.span(&all_day(day, day)), "Wed 16 Dec 2026");
        assert_eq!(German.span(&all_day(day, day)), "Mi, 16. Dez. 2026");
    }

    #[test]
    fn a_change_names_the_series_or_occurrence_it_is_to() {
        let repeat = InvitationChange {
            repeat: Some(RepeatChange {
                from: by(weekly(&[2, 4])),
                to: by(weekly(&[2, 5])),
            }),
            ..change(ChangedPart::Series)
        };
        let place = InvitationChange {
            location: Some(PlaceChange {
                from: Some("A".into()),
                to: Some("B".into()),
            }),
            ..change(ChangedPart::Occurrence)
        };
        assert_eq!(
            told(&[repeat, place]),
            [
                "Series: New repeat: Weekly on Tue, Fri (was Weekly on Tue, Thu)\n\
                 Occurrence of Wed 23 Dec 2026: New place: B (was A)",
                "Serie: Neue Wiederholung: Wöchentlich am Di, Fr (bisher Wöchentlich am Di, Do)\n\
                 Vorkommen am Mi, 23. Dez. 2026: Neuer Ort: B (bisher A)",
            ]
        );
    }

    #[test]
    fn an_untitled_invitation_is_called_one() {
        assert_eq!(text(German, Some("Planung"), &[]).title, "Planung");
        assert_eq!(text(English, None, &[]).title, "Invitation");
        assert_eq!(text(German, None, &[]).title, "Einladung");
    }

    /// The same German as the window's `repeat-summary.test.ts`.
    #[test]
    fn a_repeat_is_told_in_german_as_the_window_does() {
        let of = |unit| RepeatParts {
            unit,
            ..weekly(&[])
        };
        let nth = |weekday, ordinal| RepeatWeekday {
            weekday,
            ordinal: Some(ordinal),
        };
        let month = |number, leap| RepeatMonth { number, leap };
        let until = |date: &str, time: Option<&str>| {
            Some(RepeatUntil {
                date: date.into(),
                time: time.map(Into::into),
            })
        };
        let cases = [
            (
                RepeatSummary {
                    excluded_dates: 5,
                    ..by(RepeatParts {
                        interval: 2,
                        until: until("2026-12-31", Some("12:15")),
                        ..weekly(&[3])
                    })
                },
                "Alle 2 Wochen am Mi, bis 31. Dez. 2026 um 12:15, 5 ausgenommen",
            ),
            (RepeatSummary::default(), "Keine Wiederholung"),
            (
                RepeatSummary {
                    repeats: true,
                    extra_dates: 1,
                    ..RepeatSummary::default()
                },
                "Keine Wiederholungsregel, plus 1 Zusatztermin",
            ),
            (
                RepeatSummary {
                    repeats: true,
                    rules: vec![RepeatRule::Unreadable {
                        raw: "FREQ=NEVER".into(),
                    }],
                    ..RepeatSummary::default()
                },
                "Benutzerdefinierte Wiederholung (FREQ=NEVER)",
            ),
            (
                RepeatSummary {
                    clock: Some(RepeatClock::Zone {
                        name: "New York".into(),
                    }),
                    ..by(weekly(&[]))
                },
                "Wöchentlich, Zeitzone New York",
            ),
            (
                RepeatSummary {
                    clock: Some(RepeatClock::Local),
                    ..by(weekly(&[]))
                },
                "Wöchentlich, Ortszeit",
            ),
            (
                by(RepeatParts {
                    interval: 90,
                    count: Some(2),
                    ..of(RepeatUnit::Second)
                }),
                "Alle 90 Sekunden, 2-mal",
            ),
            (
                by(RepeatParts {
                    until: until("2026-12-20", None),
                    ..of(RepeatUnit::Day)
                }),
                "Täglich, bis 20. Dez. 2026",
            ),
            (
                by(RepeatParts {
                    weekdays: vec![nth(2, 3), nth(3, -1)],
                    ..of(RepeatUnit::Month)
                }),
                "Monatlich am 3. Dienstag, letzten Mittwoch",
            ),
            (
                by(RepeatParts {
                    month_days: vec![15, -1, -3],
                    ..of(RepeatUnit::Month)
                }),
                "Monatlich am 15., letzten Tag, 3.-letzten Tag",
            ),
            (
                by(RepeatParts {
                    months: vec![month(3, false), month(5, true)],
                    scale: Some("HEBREW".into()),
                    ..of(RepeatUnit::Year)
                }),
                "Jährlich im März, Mai (Schaltmonat), im Kalendersystem HEBREW",
            ),
            (
                by(RepeatParts {
                    hours: vec![10, 11],
                    minutes: vec![0, 30],
                    seconds: vec![0, 15],
                    ..of(RepeatUnit::Day)
                }),
                "Täglich, Stunden 10, 11, Minuten 0, 30, Sekunden 0, 15",
            ),
            (
                by(RepeatParts {
                    year_days: vec![1, 349],
                    weeks: vec![20],
                    positions: vec![-1],
                    ..of(RepeatUnit::Year)
                }),
                "Jährlich, Tage des Jahres 1, 349, Wochen 20, Position -1",
            ),
            (
                by(RepeatParts {
                    week_start: Some(7),
                    invalid_dates: Some(InvalidDates::Backward),
                    ..weekly(&[])
                }),
                "Wöchentlich, Wochenbeginn Sonntag, ungültiges Datum wird vorgezogen",
            ),
        ];
        for (summary, german) in cases {
            assert_eq!(German.repeat(&summary), german);
        }
    }

    fn reminder(location: Option<&str>) -> ReminderView {
        ReminderView {
            calendar_id: 1,
            uid: "a".into(),
            recurrence_id: None,
            trigger_at: "2026-12-16T17:50:00Z".into(),
            title: "Standup".into(),
            location: location.map(Into::into),
            meeting_url: None,
            start_at: Some("2026-12-16T18:00:00Z".into()),
            end_at: Some("2026-12-16T18:15:00Z".into()),
        }
    }

    #[test]
    fn a_reminder_tells_its_start_relative_to_now() {
        let cases = [
            ("17:50:00", "in 10 min", "in 10 Min."),
            ("18:00:00", "starting now", "beginnt jetzt"),
            ("18:00:15", "started just now", "hat gerade begonnen"),
            ("18:00:59", "started just now", "hat gerade begonnen"),
            ("18:01:00", "started 1 min ago", "hat vor 1 Min. begonnen"),
            ("18:01:59", "started 1 min ago", "hat vor 1 Min. begonnen"),
        ];
        let single = Notification {
            id: 1,
            meeting: false,
            summary: false,
            reminders: vec![reminder(Some("Room 1"))],
        };
        for (now, english, german) in cases {
            let now = format!("2026-12-16T{now}Z").parse().unwrap();
            for (language, relative) in [(English, english), (German, german)] {
                assert_eq!(
                    language.reminder(&single, "Europe/Berlin", now),
                    Text {
                        title: "Standup".into(),
                        body: format!("{relative} · 19:00–19:15 · Room 1"),
                    }
                );
            }
        }
    }

    #[test]
    fn a_summary_tells_how_many_reminders_it_covers() {
        let summary = Notification {
            id: 1,
            meeting: false,
            summary: true,
            reminders: vec![reminder(None); 4],
        };
        let told = |language: Language| {
            let text = language.reminder(&summary, "UTC", Timestamp::UNIX_EPOCH);
            [text.title, text.body]
        };
        assert_eq!(told(English), ["4 Reminders", "Open to list them"]);
        assert_eq!(
            told(German),
            ["4 Erinnerungen", "Öffnen, um sie anzuzeigen"]
        );
    }
}
