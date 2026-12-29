// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Target hours (#601): what the connected login is expected to work on a
//! date. Clockodo returns settings rows, never a period's total, so the
//! target is computed here, as is what Absences and Nonbusiness days take
//! off it (#816).

use jiff::civil::Date;

use super::clockodo::absence_reduces_target;
use super::store::{StoredAbsence, StoredNonbusinessDay, StoredTargetHours, TargetSchedule};

const MS_PER_HOUR: f64 = 3_600_000.0;

/// The scheduled target for `date` in milliseconds, not yet reduced: what the
/// row that applies to it says, or `None` when no row covers it. A covered
/// date may be 0.
pub(crate) fn target_ms(rows: &[StoredTargetHours], date: Date) -> Option<i64> {
    // Plain ISO dates compare lexicographically.
    let day = date.to_string();
    let row = rows
        .iter()
        .filter(|row| row.since <= day && row.until.as_ref().is_none_or(|until| day <= *until))
        .max_by(|a, b| a.since.cmp(&b.since).then(a.id.cmp(&b.id)))?;
    let hours = match &row.schedule {
        TargetSchedule::Weekly { hours } => hours[weekday(date)],
        TargetSchedule::Monthly { target, workdays } if workdays[weekday(date)] => {
            let in_month = date
                .first_of_month()
                .series(jiff::Span::new().days(1))
                .take_while(|other| other.month() == date.month())
                .filter(|other| workdays[weekday(*other)])
                .count();
            target / in_month as f64
        }
        TargetSchedule::Monthly { .. } => 0.0,
    };
    Some((hours * MS_PER_HOUR).round() as i64)
}

/// The part of `date`'s target that its Absences and Nonbusiness days leave to
/// work (#816), from 0 to 1. Shares add up, so two halves leave nothing, and a date is never taken
/// off twice.
pub(crate) fn share_left(
    absences: &[StoredAbsence],
    nonbusiness_days: &[StoredNonbusinessDay],
    date: Date,
) -> f64 {
    let day = date.to_string();
    let absent = absences
        .iter()
        .filter(|one| one.since <= day && day <= one.until && absence_reduces_target(one))
        .map(|one| one.half_day);
    let closed = nonbusiness_days
        .iter()
        .filter(|one| one.date == day)
        .map(|one| one.half_day);
    let off: f64 = absent
        .chain(closed)
        .map(|half_day| if half_day { 0.5 } else { 1.0 })
        .sum();
    1.0 - off.min(1.0)
}

/// `date`'s index in a Monday-first week.
fn weekday(date: Date) -> usize {
    date.weekday().to_monday_zero_offset() as usize
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    const HOUR: i64 = 3_600_000;
    const MON_TO_FRI: [bool; 7] = [true, true, true, true, true, false, false];

    fn row(
        id: i64,
        since: &str,
        until: Option<&str>,
        schedule: TargetSchedule,
    ) -> StoredTargetHours {
        StoredTargetHours {
            id,
            user_id: 42,
            since: since.into(),
            until: until.map(Into::into),
            schedule,
        }
    }

    fn daily(hours: f64) -> TargetSchedule {
        TargetSchedule::Weekly { hours: [hours; 7] }
    }

    #[test]
    fn a_weekly_row_gives_each_weekday_its_own_hours() {
        let part_time = TargetSchedule::Weekly {
            hours: [8.5, 7.0, 6.0, 5.0, 0.0, 0.0, 1.0],
        };
        let rows = [row(1, "2026-01-01", None, part_time)];
        assert_eq!(target_ms(&rows, date(2026, 12, 14)), Some(30_600_000));
        assert_eq!(target_ms(&rows, date(2026, 12, 18)), Some(0));
        assert_eq!(target_ms(&rows, date(2026, 12, 20)), Some(HOUR));
    }

    #[test]
    fn a_monthly_row_is_shared_by_the_workdays_of_the_dates_own_month() {
        let monthly = TargetSchedule::Monthly {
            target: 160.0,
            workdays: MON_TO_FRI,
        };
        let rows = [row(1, "2026-01-01", None, monthly)];
        // February 2026 has 20 workdays, December 23.
        assert_eq!(target_ms(&rows, date(2026, 2, 27)), Some(8 * HOUR));
        assert_eq!(target_ms(&rows, date(2026, 12, 14)), Some(25_043_478));
        assert_eq!(target_ms(&rows, date(2026, 2, 28)), Some(0));
    }

    #[test]
    fn a_monthly_row_without_workdays_is_zero() {
        let monthly = TargetSchedule::Monthly {
            target: 160.0,
            workdays: [false; 7],
        };
        let rows = [row(1, "2026-01-01", None, monthly)];
        assert_eq!(target_ms(&rows, date(2026, 12, 14)), Some(0));
    }

    #[test]
    fn a_row_covers_both_of_its_boundary_dates_and_nothing_outside() {
        let rows = [row(1, "2026-12-15", Some("2026-12-16"), daily(8.0))];
        assert_eq!(target_ms(&rows, date(2026, 12, 14)), None);
        assert_eq!(target_ms(&rows, date(2026, 12, 15)), Some(8 * HOUR));
        assert_eq!(target_ms(&rows, date(2026, 12, 16)), Some(8 * HOUR));
        assert_eq!(target_ms(&rows, date(2026, 12, 17)), None);
    }

    #[test]
    fn the_latest_start_wins_then_the_highest_id() {
        let rows = [
            row(3, "2026-12-01", None, daily(6.0)),
            row(2, "2026-12-01", None, daily(5.0)),
            row(9, "2026-01-01", None, daily(8.0)),
        ];
        assert_eq!(target_ms(&rows, date(2026, 12, 14)), Some(6 * HOUR));
        assert_eq!(target_ms(&rows, date(2026, 11, 30)), Some(8 * HOUR));
    }
}
