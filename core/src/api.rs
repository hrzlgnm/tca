// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! What every command shares, whichever domain answers it: the error it
//! rejects with, and the Display zone's range window (ADR 0024).

use std::fmt;

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use serde::Serialize;

use crate::{logging, logging::Sanitized, store::StoreError};

/// The longest range either domain's range read answers, in days: a leap
/// year.
const MAX_RANGE_DAYS: i32 = 366;

/// What every failed command answers with: a kind to branch on, a message
/// to show, and the flat optional specifics a consumer may act on.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub kind: ErrorKind,
    pub message: String,
    /// The form field a validation refusal is about, when it names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<ErrorField>,
    /// What discovery tried before giving up, one line per URL: its
    /// presence, not the kind, is what opens the Advanced field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tried: Option<Vec<String>>,
    /// On `internal` only: the short reference of the redacted record this
    /// failure left in the log, so a report can be tied to that exact event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic_id: Option<String>,
}

/// The closed set of error kinds (ADR 0007, ADR 0022). `internal` covers a
/// store or runtime failure nothing the user did caused.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    Validation,
    NotFound,
    ReadOnly,
    NeedsLogin,
    Network,
    DoubleBooking,
    StaleMapping,
    AlreadySynced,
    BookingUncertain,
    Internal,
}

impl ErrorKind {
    /// The closed record name, shared by the log and the forwarder's check.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Validation => "validation",
            Self::NotFound => "not_found",
            Self::ReadOnly => "read_only",
            Self::NeedsLogin => "needs_login",
            Self::Network => "network",
            Self::DoubleBooking => "double_booking",
            Self::StaleMapping => "stale_mapping",
            Self::AlreadySynced => "already_synced",
            Self::BookingUncertain => "booking_uncertain",
            Self::Internal => "internal",
        }
    }
}

/// The form field a validation refusal is about: only the fields the repeat
/// form marks today.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorField {
    Interval,
    Weekdays,
    Count,
    Until,
}

impl ApiError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        // A failure the user cannot act on leaves one redacted record, and
        // the error carries its short reference: the message stays generic
        // in the UI, and the reference finds the event in the log.
        let diagnostic_id = matches!(kind, ErrorKind::Internal).then(|| {
            let id = logging::next_operation_id();
            logging::Record::new(
                logging::Level::Error,
                logging::Category::Command,
                logging::Operation::COMMAND,
            )
            .operation_id(id)
            .field(logging::Field::Kind("internal"))
            .field(logging::Field::Hex("diagnostic", id))
            .emit();
            format!("{id:x}")
        });
        Self {
            kind,
            message: message.into(),
            field: None,
            tried: None,
            diagnostic_id,
        }
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Validation, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }

    /// Marks which form field this refusal is about.
    pub fn with_field(mut self, field: ErrorField) -> Self {
        self.field = Some(field);
        self
    }

    /// Carries what discovery tried, which opens the Advanced field.
    pub fn with_tried(mut self, tried: Vec<String>) -> Self {
        self.tried = Some(tried);
        self
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        Self::new(ErrorKind::Internal, err.to_string())
    }
}

/// The instants from `from_date`'s midnight to the midnight after
/// `to_date`, in the Display zone: the window a range covers. Validates
/// the dates and the range's length.
pub fn range_window(
    from_date: &str,
    to_date: &str,
    display_zone_name: &str,
) -> Result<std::ops::Range<Timestamp>, ApiError> {
    let display = display_zone(display_zone_name)?;
    let date = |text: &str| {
        text.parse::<Date>()
            .map_err(|_| ApiError::validation(format!("{text:?} is not a YYYY-MM-DD date")))
    };
    let (from, to) = (date(from_date)?, date(to_date)?);
    if to < from {
        return Err(ApiError::validation("the range ends before it starts"));
    }
    let days = from
        .until(to)
        .map_err(|err| ApiError::validation(err.to_string()))?
        .get_days()
        + 1;
    if days > MAX_RANGE_DAYS {
        return Err(ApiError::validation(format!(
            "a range spans at most {MAX_RANGE_DAYS} days, not {days}"
        )));
    }
    let midnight = |day: Date| {
        day.to_zoned_datetime(display.clone())
            .map(|zoned| zoned.timestamp())
            .map_err(|err| ApiError::validation(err.to_string()))
    };
    let after = to
        .tomorrow()
        .map_err(|err| ApiError::validation(err.to_string()))?;
    Ok(midnight(from)?..midnight(after)?)
}

pub(crate) fn display_zone(name: &str) -> Result<TimeZone, ApiError> {
    TimeZone::get(name)
        .map_err(|_| ApiError::validation(format!("{name:?} is not a known time zone")))
}

impl Sanitized for ApiError {
    fn kind(&self) -> &'static str {
        self.kind.name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_internal_error_carries_a_reference_to_its_redacted_record() {
        let (error, records) = logging::capture(|| ApiError::new(ErrorKind::Internal, "CANARY"));
        let reference = error
            .diagnostic_id
            .expect("internal errors carry a reference");
        assert_eq!(records.len(), 1);
        let line = records[0].to_string();
        assert!(!line.contains("CANARY"), "{line}");
        assert!(line.contains("kind=internal"), "{line}");
        let id = i64::from_str_radix(&reference, 16).unwrap();
        assert!(line.contains(&format!("diagnostic={reference}")), "{line}");
        assert_eq!(records[0].operation_id as i64, id);
    }

    #[test]
    fn an_actionable_error_mints_no_reference_and_no_record() {
        let (error, records) = logging::capture(|| ApiError::validation("bad range"));
        assert!(error.diagnostic_id.is_none());
        assert!(records.is_empty());
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn api_error_displays_its_message() {
        let error = ApiError::validation("what failed");
        assert_eq!(error.to_string(), "what failed");
        assert_eq!(error.kind.name(), "validation");
    }

    #[test]
    fn range_window_refuses_bad_dates_zones_order_and_length() {
        assert!(range_window("bad", "2026-12-14", "UTC").is_err());
        assert!(range_window("2026-12-14", "bad", "UTC").is_err());
        assert!(range_window("2026-12-14", "2026-12-13", "UTC").is_err());
        assert!(range_window("2026-01-01", "2027-12-31", "UTC").is_err());
        assert!(range_window("2026-12-14", "2026-12-14", "Not/AZone").is_err());
        let window = range_window("2026-12-14", "2026-12-14", "UTC").unwrap();
        assert_eq!(window.end.as_second() - window.start.as_second(), 86400);
    }
}
