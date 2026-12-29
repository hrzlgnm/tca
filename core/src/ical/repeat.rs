// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! How an Event repeats, as data: the window and the shell word it in the
//! user's language (ADR 0027). [`fmt::Display`] is its English, which the
//! shell's notifications show.

use std::fmt::{self, Display};

use ical::recur::{
    IcalRecurDateTime, IcalRecurFreq, IcalRecurRule, IcalRecurSkip, IcalRecurWeekday,
};
use serde::{Deserialize, Serialize};

use super::{Clock, iso_of, until_date, until_round_trips, until_time};

/// Everything the Primary writes about its repeat. Nothing is dropped,
/// however unusual.
#[derive(specta::Type, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeatSummary {
    /// Whether it repeats at all; a Series of single dates does so without
    /// a rule.
    pub repeats: bool,
    pub rules: Vec<RepeatRule>,
    /// How many single dates are added.
    pub extra_dates: u32,
    /// How many single dates are excluded.
    pub excluded_dates: u32,
    /// The clock it runs on, only where a change of it is told.
    pub clock: Option<RepeatClock>,
}

/// One rule of a [`RepeatSummary`].
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RepeatRule {
    Parts(Box<RepeatParts>),
    /// A rule that can't be read, as written.
    Unreadable {
        raw: String,
    },
}

/// What a readable rule says. An empty list or `null` is a part it leaves out.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeatParts {
    pub unit: RepeatUnit,
    /// At least 1.
    pub interval: u32,
    pub weekdays: Vec<RepeatWeekday>,
    /// Negative ones count from the month's end.
    pub month_days: Vec<i8>,
    pub months: Vec<RepeatMonth>,
    pub hours: Vec<u8>,
    pub minutes: Vec<u8>,
    pub seconds: Vec<u8>,
    pub year_days: Vec<i16>,
    pub weeks: Vec<i8>,
    pub positions: Vec<i16>,
    /// The calendar scale it counts in.
    pub scale: Option<String>,
    /// The ISO weekday its weeks start on, unless Monday.
    pub week_start: Option<u8>,
    pub invalid_dates: Option<InvalidDates>,
    pub count: Option<u32>,
    pub until: Option<RepeatUntil>,
}

#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatUnit {
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Year,
}

/// A weekday of a rule, such as every Tuesday or only the third.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeatWeekday {
    /// ISO, 1 = Monday to 7 = Sunday.
    pub weekday: u8,
    /// Which one of the month or year; negative ones count from its end.
    pub ordinal: Option<i16>,
}

#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeatMonth {
    /// 1 = January.
    pub number: u8,
    pub leap: bool,
}

/// Where a rule moves a date that does not exist.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InvalidDates {
    Backward,
    Forward,
}

/// The end of a rule, on the Series' clock.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeatUntil {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// `HH:MM` or `HH:MM:SS`, only when the date alone would mislead about
    /// which Occurrence is the last.
    pub time: Option<String>,
}

/// The clock a Series runs on.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RepeatClock {
    Utc,
    /// The clock of wherever the reader is.
    Local,
    /// The city of a zone, or its name where it has none.
    Zone {
        name: String,
    },
}

impl RepeatRule {
    /// Reads a rule. `clock` and `start` place its end, `until_utc` says
    /// whether that is written in UTC.
    pub(super) fn of(
        rule: &IcalRecurRule,
        start: Option<IcalRecurDateTime>,
        clock: Option<&Clock>,
        until_utc: bool,
    ) -> Self {
        Self::Parts(Box::new(RepeatParts {
            unit: match rule.freq {
                IcalRecurFreq::Secondly => RepeatUnit::Second,
                IcalRecurFreq::Minutely => RepeatUnit::Minute,
                IcalRecurFreq::Hourly => RepeatUnit::Hour,
                IcalRecurFreq::Daily => RepeatUnit::Day,
                IcalRecurFreq::Weekly => RepeatUnit::Week,
                IcalRecurFreq::Monthly => RepeatUnit::Month,
                IcalRecurFreq::Yearly => RepeatUnit::Year,
            },
            interval: rule.interval.max(1),
            weekdays: rule
                .by_day
                .iter()
                .map(|day| RepeatWeekday {
                    weekday: iso_of(day.weekday),
                    ordinal: day.ordinal,
                })
                .collect(),
            month_days: rule.by_month_day.clone(),
            months: rule
                .by_month
                .iter()
                .map(|month| RepeatMonth {
                    number: month.number,
                    leap: month.leap,
                })
                .collect(),
            hours: rule.by_hour.clone(),
            minutes: rule.by_minute.clone(),
            seconds: rule.by_second.clone(),
            year_days: rule.by_year_day.clone(),
            weeks: rule.by_week_no.clone(),
            positions: rule.by_set_pos.clone(),
            scale: rule.scale.clone(),
            week_start: (rule.week_start != IcalRecurWeekday::Monday)
                .then(|| iso_of(rule.week_start)),
            invalid_dates: match rule.skip {
                IcalRecurSkip::Omit => None,
                IcalRecurSkip::Backward => Some(InvalidDates::Backward),
                IcalRecurSkip::Forward => Some(InvalidDates::Forward),
            },
            count: rule.count,
            until: rule
                .until
                .map(|until| RepeatUntil::of(until, start, clock, until_utc)),
        }))
    }
}

impl RepeatUntil {
    fn of(
        until: IcalRecurDateTime,
        start: Option<IcalRecurDateTime>,
        clock: Option<&Clock>,
        until_utc: bool,
    ) -> Self {
        let date = match clock {
            Some(clock) => until_date(until, clock, until_utc),
            None => format!("{:04}-{:02}-{:02}", until.year, until.month, until.day),
        };
        // The date alone hides the cutoff time: show it when moving the
        // bound to DTSTART's wall time would change which Occurrences count.
        let time = clock
            .zip(start)
            .filter(|(clock, start)| {
                !clock.date && !until_round_trips(until, *start, clock, until_utc)
            })
            .map(|(clock, _)| until_time(until, clock, until_utc));
        Self { date, time }
    }
}

impl Display for RepeatSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.repeats {
            f.write_str("Does not repeat")?;
        } else if self.rules.is_empty() {
            f.write_str("No repeat rule")?;
        } else {
            f.write_str(&joined(&self.rules, "; ", ToString::to_string))?;
        }
        match self.extra_dates {
            0 => {}
            1 => f.write_str(", plus 1 extra date")?,
            dates => write!(f, ", plus {dates} extra dates")?,
        }
        if self.excluded_dates > 0 {
            write!(f, ", {} excluded", self.excluded_dates)?;
        }
        match &self.clock {
            Some(clock) => write!(f, ", {clock}"),
            None => Ok(()),
        }
    }
}

impl Display for RepeatRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parts(parts) => parts.fmt(f),
            Self::Unreadable { raw } => write!(f, "Custom repeat ({raw})"),
        }
    }
}

impl Display for RepeatParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (unit, single) = match self.unit {
            RepeatUnit::Second => ("second", "Every second"),
            RepeatUnit::Minute => ("minute", "Every minute"),
            RepeatUnit::Hour => ("hour", "Every hour"),
            RepeatUnit::Day => ("day", "Daily"),
            RepeatUnit::Week => ("week", "Weekly"),
            RepeatUnit::Month => ("month", "Monthly"),
            RepeatUnit::Year => ("year", "Yearly"),
        };
        match self.interval {
            1 => f.write_str(single)?,
            interval => write!(f, "Every {interval} {unit}s")?,
        }
        self.fmt_days(f)?;
        self.fmt_qualifiers(f)?;
        if let Some(count) = self.count {
            let times = if count == 1 { "time" } else { "times" };
            write!(f, ", {count} {times}")?;
        }
        match &self.until {
            Some(until) => write!(f, ", until {until}"),
            None => Ok(()),
        }
    }
}

impl RepeatParts {
    /// The weekdays, days of the month and months it names.
    fn fmt_days(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.weekdays.is_empty() {
            let days = joined(&self.weekdays, ", ", |day| {
                let name = weekday_name(day.weekday);
                match day.ordinal {
                    None => name[..3].to_owned(),
                    Some(ordinal) => format!("the {} {name}", ordinal_text(ordinal)),
                }
            });
            write!(f, " on {days}")?;
        }
        if !self.month_days.is_empty() {
            let days = joined(&self.month_days, ", ", |day| match day {
                -1 => "the last day".to_owned(),
                day if *day < 0 => format!("{} days from the end", day.unsigned_abs()),
                day => format!("day {day}"),
            });
            write!(f, " on {days}")?;
        }
        if !self.months.is_empty() {
            let months = joined(&self.months, ", ", |month| {
                let leap = if month.leap { " (leap)" } else { "" };
                format!("{}{leap}", month_name(month.number))
            });
            write!(f, " in {months}")?;
        }
        Ok(())
    }

    /// What it says besides its days, months and end.
    fn fmt_qualifiers(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        numbers(f, "hours", &self.hours)?;
        numbers(f, "minutes", &self.minutes)?;
        numbers(f, "seconds", &self.seconds)?;
        numbers(f, "days of the year", &self.year_days)?;
        numbers(f, "weeks", &self.weeks)?;
        numbers(f, "position", &self.positions)?;
        if let Some(scale) = &self.scale {
            write!(f, ", on the {scale} calendar")?;
        }
        if let Some(weekday) = self.week_start {
            write!(f, ", weeks start {}", weekday_name(weekday))?;
        }
        match self.invalid_dates {
            None => {}
            Some(InvalidDates::Backward) => f.write_str(", moving an invalid date back")?,
            Some(InvalidDates::Forward) => f.write_str(", moving an invalid date forward")?,
        }
        Ok(())
    }
}

impl Display for RepeatUntil {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&pretty_date(&self.date))?;
        match &self.time {
            Some(time) => write!(f, " at {time}"),
            None => Ok(()),
        }
    }
}

/// A clock as people call it: `New York time` for `America/New_York`.
impl Display for RepeatClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Utc => f.write_str("UTC"),
            Self::Local => f.write_str("local time"),
            Self::Zone { name } if name.to_ascii_lowercase().ends_with("time") => f.write_str(name),
            Self::Zone { name } => write!(f, "{name} time"),
        }
    }
}

fn joined<T>(items: &[T], separator: &str, word: impl Fn(&T) -> String) -> String {
    items.iter().map(word).collect::<Vec<_>>().join(separator)
}

fn numbers<T: ToString>(f: &mut fmt::Formatter<'_>, what: &str, values: &[T]) -> fmt::Result {
    if values.is_empty() {
        return Ok(());
    }
    write!(f, ", {what} {}", joined(values, ", ", T::to_string))
}

/// `3rd`; counted from the end: `last`, `2nd-to-last`.
fn ordinal_text(ordinal: i16) -> String {
    let place = ordinal.unsigned_abs();
    let suffix = match (place % 100, place % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    match ordinal {
        -1 => "last".to_owned(),
        ..0 => format!("{place}{suffix}-to-last"),
        0.. => format!("{place}{suffix}"),
    }
}

/// An ISO weekday's full name.
fn weekday_name(iso: u8) -> &'static str {
    const NAMES: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    NAMES[usize::from(iso).saturating_sub(1) % 7]
}

fn month_name(number: u8) -> &'static str {
    const NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    NAMES[usize::from(number).saturating_sub(1) % 12]
}

/// `YYYY-MM-DD` as a summary reads it: `31 Mar 2027`.
fn pretty_date(iso: &str) -> String {
    let mut parts = iso.split('-');
    let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return iso.to_owned();
    };
    let Ok(month) = month.parse() else {
        return iso.to_owned();
    };
    let day = day.trim_start_matches('0');
    format!("{day} {} {year}", &month_name(month)[..3])
}
