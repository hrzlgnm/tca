// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! What the UI sees of Time tracking: Time entries, Absences, Nonbusiness
//! days, Target hours and customer colors, and the read of a range of them.

use std::collections::HashMap;

use jiff::{Timestamp, civil::Date};
use serde::{Deserialize, Serialize};

use super::{
    store::{StoredAbsence, StoredNonbusinessDay, StoredTimeCustomerColor, StoredTimeEntry},
    targets::{share_left, target_ms},
};
use crate::{
    api::{ApiError, ErrorKind, range_window},
    store::Store,
};

/// [`get_time_tracking_range`]'s question. Dates are in the Display zone;
/// both ends are included.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeTrackingRangeQuery {
    pub from_date: String,
    pub to_date: String,
    /// An IANA zone name, from `Intl`.
    pub display_zone: String,
}

/// A Time entry in the lane, read-only: a span of work in the Time
/// tracker, clipped to the range asked for.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeEntryView {
    pub id: i64,
    /// RFC 3339 in UTC.
    pub start: String,
    pub end: String,
    pub customer: String,
    pub project: Option<String>,
    pub service: String,
    pub text: Option<String>,
    pub billable: bool,
    /// The range cut this entry's span (#126 review): its shown
    /// start/end are clipped, so it must never be edited from them.
    pub clipped: bool,
    /// The ids it was booked with (#126), when Clockodo listed them;
    /// the editor pre-fills from these.
    pub customer_id: Option<i64>,
    pub project_id: Option<i64>,
    pub subproject_id: Option<i64>,
    pub service_id: Option<i64>,
    /// The local override, else Clockodo's customer color; absent when unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_code: Option<i64>,
}

/// One known customer's Clockodo and tca-local color settings.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeCustomerColorView {
    pub customer_id: i64,
    pub customer: String,
    pub clockodo_color: Option<i64>,
    pub override_color: Option<i64>,
    pub color_code: Option<i64>,
}

/// An un-clipped snapshot the UI opened before editing a Time entry.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeEntrySnapshot {
    pub id: i64,
    /// RFC 3339 in UTC.
    pub start: String,
    pub end: String,
    pub customer: String,
    pub project: Option<String>,
    pub service: String,
    pub text: Option<String>,
    pub billable: bool,
    pub customer_id: Option<i64>,
    pub project_id: Option<i64>,
    pub subproject_id: Option<i64>,
    pub service_id: Option<i64>,
}

/// An Absence's approval status in the Time tracker (#128), as the
/// tracker assigned it: tca never sends one.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AbsenceStatus {
    Enquired,
    Approved,
    Declined,
    ApprovalCancelled,
    Cancelled,
}

impl AbsenceStatus {
    fn of(status: i64) -> Self {
        match status {
            1 => Self::Approved,
            2 => Self::Declined,
            3 => Self::ApprovalCancelled,
            4 => Self::Cancelled,
            _ => Self::Enquired,
        }
    }
}

/// An Absence in the lane (#128): a span of calendar dates in the Time
/// tracker, for the connected login only. `endDate` is the resolved
/// end — the start date for a single-day Absence. `absenceType` is
/// Clockodo's fixed enum (1 holiday from quota … 3 reduction of
/// overtime, the hour-based type … 15 sick day with benefit).
#[derive(specta::Type, Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AbsenceView {
    pub id: i64,
    pub start_date: String,
    pub end_date: String,
    pub absence_type: i64,
    pub status: AbsenceStatus,
    pub half_day: bool,
    /// The overtime-reduction hours, for the hour-based type only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count_hours: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sick_note: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The note co-workers see.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_note: Option<String>,
    /// Working days the Absence covers, as the tracker counts them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count_days: Option<f64>,
}

/// A stored Absence as the lane shows it.
pub(crate) fn absence_view(absence: StoredAbsence) -> AbsenceView {
    AbsenceView {
        id: absence.id,
        start_date: absence.since,
        end_date: absence.until,
        absence_type: absence.absence_type,
        status: AbsenceStatus::of(absence.status),
        half_day: absence.half_day,
        count_hours: absence.count_hours,
        sick_note: absence.sick_note,
        note: absence.note,
        public_note: absence.public_note,
        count_days: absence.count_days,
    }
}

/// A Nonbusiness day in the lane (#600): it reduces the date's Target hours
/// (#816) but never blocks a booking.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NonbusinessDayView {
    /// A plain calendar date.
    pub date: String,
    /// As Clockodo names it, verbatim.
    pub name: String,
    /// Clockodo doesn't say which half is off.
    pub half_day: bool,
}

fn nonbusiness_day_view(day: StoredNonbusinessDay) -> NonbusinessDayView {
    NonbusinessDayView {
        date: day.date,
        name: day.name,
        half_day: day.half_day,
    }
}

/// The connected login's Target hours for one date (#601), in milliseconds,
/// less what its Absences and Nonbusiness days take off (#816).
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetHoursView {
    /// A plain calendar date.
    pub date: String,
    pub ms: i64,
}

/// [`get_time_tracking_range`]'s answer.
#[derive(specta::Type, Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeTrackingRangeView {
    pub time_entries: Vec<TimeEntryView>,
    /// The connected login's Absences overlapping the range (#128).
    pub absences: Vec<AbsenceView>,
    /// The connected login's Nonbusiness days in the range (#600), by
    /// date, then name.
    pub nonbusiness_days: Vec<NonbusinessDayView>,
    /// The Target hours of each date in the range that has any set (#601),
    /// by date: a target of 0 is listed, a date without one is not.
    pub targets: Vec<TargetHoursView>,
}

/// The cached Time entries, Absences, Nonbusiness days and Target hours from
/// `fromDate` to `toDate` in the Display zone. Entries are clipped to the
/// range; Absences (#128), Nonbusiness days (#600) and Target hours (#601)
/// match it by plain calendar date.
pub fn get_time_tracking_range(
    store: &Store,
    query: &TimeTrackingRangeQuery,
) -> Result<TimeTrackingRangeView, ApiError> {
    let window = range_window(&query.from_date, &query.to_date, &query.display_zone)?;
    let absences = store.absences_overlapping(&query.from_date, &query.to_date)?;
    let nonbusiness_days = store.nonbusiness_days_between(&query.from_date, &query.to_date)?;
    Ok(TimeTrackingRangeView {
        time_entries: time_entries(store, &window)?,
        targets: targets(store, query, &absences, &nonbusiness_days)?,
        absences: absences.into_iter().map(absence_view).collect(),
        nonbusiness_days: nonbusiness_days
            .into_iter()
            .map(nonbusiness_day_view)
            .collect(),
    })
}

/// Each covered date's Target hours in the range, less what its Absences and
/// Nonbusiness days take off (#816).
fn targets(
    store: &Store,
    query: &TimeTrackingRangeQuery,
    absences: &[StoredAbsence],
    nonbusiness_days: &[StoredNonbusinessDay],
) -> Result<Vec<TargetHoursView>, ApiError> {
    let rows = store.target_hours()?;
    let date = |text: &str| {
        text.parse::<Date>()
            .map_err(|err| ApiError::validation(err.to_string()))
    };
    let to = date(&query.to_date)?;
    Ok(date(&query.from_date)?
        .series(jiff::Span::new().days(1))
        .take_while(|day| *day <= to)
        .filter_map(|day| {
            target_ms(&rows, day).map(|ms| TargetHoursView {
                date: day.to_string(),
                ms: (ms as f64 * share_left(absences, nonbusiness_days, day)).round() as i64,
            })
        })
        .collect())
}

/// The cached Time entries overlapping `window`, clipped to it.
fn time_entries(
    store: &Store,
    window: &std::ops::Range<Timestamp>,
) -> Result<Vec<TimeEntryView>, ApiError> {
    let (from, to) = (window.start.as_second(), window.end.as_second());
    let colors: HashMap<i64, i64> = store
        .time_customer_colors()?
        .into_iter()
        .filter_map(|customer| {
            customer
                .override_color
                .or(customer.clockodo_color)
                .map(|color| (customer.customer_id, color))
        })
        .collect();
    store
        .time_entries_overlapping(from, to)?
        .into_iter()
        .map(|entry| {
            let color = entry.customer_id.and_then(|id| colors.get(&id).copied());
            time_entry_view(entry, from..to, color)
        })
        .collect()
}

/// `entry` as the lane shows it, clipped to `clip` (Unix seconds).
pub(crate) fn time_entry_view(
    entry: StoredTimeEntry,
    clip: std::ops::Range<i64>,
    color_code: Option<i64>,
) -> Result<TimeEntryView, ApiError> {
    let utc = |seconds: i64| {
        Timestamp::from_second(seconds)
            .map(|at| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
            .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))
    };
    Ok(TimeEntryView {
        id: entry.id,
        clipped: entry.since < clip.start || entry.until > clip.end,
        start: utc(entry.since.max(clip.start))?,
        end: utc(entry.until.min(clip.end))?,
        customer: entry.customer,
        project: entry.project,
        service: entry.service,
        text: entry.text,
        billable: entry.billable,
        customer_id: entry.customer_id,
        project_id: entry.project_id,
        subproject_id: entry.subproject_id,
        service_id: entry.service_id,
        color_code,
    })
}

/// Customers whose colors Clockodo has supplied for this Time tracker.
pub fn get_time_customer_colors(store: &Store) -> Result<Vec<TimeCustomerColorView>, ApiError> {
    Ok(store
        .time_customer_colors()?
        .into_iter()
        .map(time_customer_color_view)
        .collect())
}

fn time_customer_color_view(customer: StoredTimeCustomerColor) -> TimeCustomerColorView {
    TimeCustomerColorView {
        customer_id: customer.customer_id,
        customer: customer.customer,
        color_code: customer.override_color.or(customer.clockodo_color),
        clockodo_color: customer.clockodo_color,
        override_color: customer.override_color,
    }
}

/// Sets or resets a local override; tagged 24-bit RGB codes start at 0x1000000.
/// Overrides never write back to Clockodo.
pub fn set_time_customer_color(
    store: &Store,
    customer_id: i64,
    color_code: Option<i64>,
) -> Result<(), ApiError> {
    if color_code
        .is_some_and(|code| !(1..=9).contains(&code) && !(0x1000000..=0x1ffffff).contains(&code))
    {
        return Err(ApiError::validation(
            "that color is not a valid Time tracker customer color",
        ));
    }
    if !store
        .time_customer_colors()?
        .iter()
        .any(|customer| customer.customer_id == customer_id)
    {
        return Err(ApiError::not_found("that Time tracker customer is unknown"));
    }
    store.set_time_customer_color_override(customer_id, color_code)?;
    Ok(())
}
