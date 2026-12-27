// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Time tracking's tables in the shared [`Store`]: the connected Time
//! tracker, its cached Time entries, Absences, Nonbusiness days and Target
//! hours, the Tracking mappings and the booking preferences.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::store::{Store, StoreError};

/// A Tracking mapping: the ids to book with, and their names as of the
/// booking that stored it, to label it once an id is archived or gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMapping {
    pub customer_id: i64,
    pub customer: String,
    pub project_id: Option<i64>,
    pub project: Option<String>,
    pub subproject_id: Option<i64>,
    pub subproject: Option<String>,
    pub service_id: i64,
    pub service: String,
    /// What was asked for; Clockodo may have booked otherwise.
    pub billable: bool,
}

/// The most recent successful booking's Choice (#126): the same ids and
/// names a Tracking mapping stores, but deliberately a different type —
/// it is keyed by nothing and is not a Tracking mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredChoice {
    pub customer_id: i64,
    pub customer: String,
    pub project_id: Option<i64>,
    pub project: Option<String>,
    pub subproject_id: Option<i64>,
    pub subproject: Option<String>,
    pub service_id: i64,
    pub service: String,
    pub billable: bool,
}

impl From<&StoredMapping> for StoredChoice {
    fn from(mapping: &StoredMapping) -> Self {
        Self {
            customer_id: mapping.customer_id,
            customer: mapping.customer.clone(),
            project_id: mapping.project_id,
            project: mapping.project.clone(),
            subproject_id: mapping.subproject_id,
            subproject: mapping.subproject.clone(),
            service_id: mapping.service_id,
            service: mapping.service.clone(),
            billable: mapping.billable,
        }
    }
}

impl From<StoredChoice> for StoredMapping {
    fn from(choice: StoredChoice) -> Self {
        Self {
            customer_id: choice.customer_id,
            customer: choice.customer,
            project_id: choice.project_id,
            project: choice.project,
            subproject_id: choice.subproject_id,
            subproject: choice.subproject,
            service_id: choice.service_id,
            service: choice.service,
            billable: choice.billable,
        }
    }
}

/// A connected tracker's effective first editable day, for today.
pub fn effective_edit_lock_of(tracker: &StoredTimeTracker) -> Option<String> {
    effective_edit_lock(
        tracker.edit_lock.as_deref(),
        tracker.edit_lock_dyn,
        utc_today(),
    )
}

/// Today in UTC, for the rolling edit lock's boundary.
fn utc_today() -> jiff::civil::Date {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%d")
        .to_string()
        .parse()
        .unwrap_or_else(|_| jiff::civil::date(1970, 1, 1))
}

/// The nine shared columns of `tracking_mappings` and `last_used_choice`.
fn choice_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredChoice> {
    Ok(StoredChoice {
        customer_id: row.get(0)?,
        customer: row.get(1)?,
        project_id: row.get(2)?,
        project: row.get(3)?,
        subproject_id: row.get(4)?,
        subproject: row.get(5)?,
        service_id: row.get(6)?,
        service: row.get(7)?,
        billable: row.get(8)?,
    })
}

fn stored_absence_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredAbsence> {
    Ok(StoredAbsence {
        id: row.get(0)?,
        since: row.get(1)?,
        until: row.get(2)?,
        absence_type: row.get(3)?,
        status: row.get(4)?,
        half_day: row.get(5)?,
        count_hours: row.get(6)?,
        sick_note: row.get(7)?,
        note: row.get(8)?,
        public_note: row.get(9)?,
        count_days: row.get(10)?,
    })
}

/// Upserts one Absence; says whether the stored row changed.
fn upsert_absence(tx: &Transaction<'_>, absence: &StoredAbsence) -> Result<bool, StoreError> {
    Ok(tx.execute(
        "INSERT INTO absences
             (id, date_since, date_until, type, status, half_day,
              count_hours, sick_note, note, public_note, count_days)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT (id) DO UPDATE SET
             date_since = excluded.date_since, date_until = excluded.date_until,
             type = excluded.type, status = excluded.status,
             half_day = excluded.half_day, count_hours = excluded.count_hours,
             sick_note = excluded.sick_note, note = excluded.note,
             public_note = excluded.public_note, count_days = excluded.count_days
         WHERE (date_since, date_until, type, status, half_day,
                count_hours, sick_note, note, public_note, count_days)
             IS NOT (excluded.date_since, excluded.date_until,
                     excluded.type, excluded.status, excluded.half_day,
                     excluded.count_hours, excluded.sick_note, excluded.note,
                     excluded.public_note, excluded.count_days)",
        params![
            absence.id,
            absence.since,
            absence.until,
            absence.absence_type,
            absence.status,
            absence.half_day,
            absence.count_hours,
            absence.sick_note,
            absence.note,
            absence.public_note,
            absence.count_days
        ],
    )? > 0)
}

/// A cached Time entry (a span of work, never a lump sum). Times are Unix
/// seconds, UTC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredTimeEntry {
    pub id: i64,
    pub since: i64,
    pub until: i64,
    pub customer: String,
    pub project: Option<String>,
    pub service: String,
    pub text: Option<String>,
    pub billable: bool,
    /// The ids it was booked with, when Clockodo listed them (#126);
    /// `None` on rows cached before they were stored — the editor then
    /// starts at the customer step instead of pre-filling.
    pub customer_id: Option<i64>,
    pub project_id: Option<i64>,
    pub subproject_id: Option<i64>,
    pub service_id: Option<i64>,
}

/// A cached Absence (#128): a period of time off in the Time tracker,
/// for the connected login only. Dates are plain calendar dates
/// (`YYYY-MM-DD`); `until` is the resolved end date — the start date
/// for a single-day Absence. `status` is Clockodo's integer
/// (0 enquired, 1 approved, 2 declined, 3 approval cancelled,
/// 4 cancelled).
#[derive(Clone, Debug, PartialEq)]
pub struct StoredAbsence {
    pub id: i64,
    pub since: String,
    pub until: String,
    pub absence_type: i64,
    pub status: i64,
    pub half_day: bool,
    pub count_hours: Option<f64>,
    pub sick_note: Option<bool>,
    /// The private note: only the user and absence admins see it.
    pub note: Option<String>,
    /// The note co-workers see.
    pub public_note: Option<String>,
    pub count_days: Option<f64>,
}

/// A customer's Clockodo color and optional tca-local override.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredTimeCustomerColor {
    pub customer_id: i64,
    pub customer: String,
    pub clockodo_color: Option<i64>,
    pub override_color: Option<i64>,
}

/// Local booking preferences for one Clockodo customer and login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCustomerBookingPreference {
    pub user_id: i64,
    pub customer_id: i64,
    pub customer: String,
    pub project_default_set: bool,
    pub project_id: Option<i64>,
    pub project: Option<String>,
    pub service_id: Option<i64>,
    pub service: Option<String>,
    pub hidden_from_picker: bool,
}

/// The connected Time tracker's row. It holds no secrets: the API key
/// lives in the keyring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredTimeTracker {
    /// The Clockodo login email.
    pub email: String,
    /// The user's own Clockodo id, which every Time entry read filters by.
    pub user_id: i64,
    pub user_name: String,
    /// Clockodo refused the stored API key; the key must be entered again.
    pub needs_login: bool,
    /// The fixed edit lock (`YYYY-MM-DD`) as last read from Clockodo (at
    /// connect, or reconciled at startup); entries starting before the
    /// effective boundary refuse writes.
    pub edit_lock: Option<String>,
    /// The rolling edit lock in days, as last read from Clockodo.
    pub edit_lock_dyn: Option<i64>,
}

/// The edit lock's first editable day from the fixed date and the
/// rolling days-back setting, whichever locks more, for `today`.
pub fn effective_edit_lock(
    fixed: Option<&str>,
    dyn_days: Option<i64>,
    today: jiff::civil::Date,
) -> Option<String> {
    let fixed = fixed.filter(|date| !date.is_empty());
    let rolling = dyn_days
        .filter(|days| *days >= 1)
        .and_then(|days| today.checked_sub(jiff::Span::new().days(days - 1)).ok())
        .map(|day| day.strftime("%Y-%m-%d").to_string());
    match (fixed, rolling) {
        (Some(fixed), Some(rolling)) => Some(fixed.to_owned().max(rolling)),
        (Some(fixed), None) => Some(fixed.to_owned()),
        (None, rolling) => rolling,
    }
}

/// [`Store::replace_time_entries`] inside an open transaction.
fn replace_time_entries_in(
    tx: &Transaction<'_>,
    window: std::ops::Range<i64>,
    entries: &[StoredTimeEntry],
) -> Result<bool, StoreError> {
    let mut changed = false;
    {
        let mut stale =
            tx.prepare("SELECT id FROM time_entries WHERE since >= ?1 AND since < ?2")?;
        let gone: Vec<i64> = stale
            .query_map([window.start, window.end], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for id in gone {
            if !entries.iter().any(|entry| entry.id == id) {
                tx.execute("DELETE FROM time_entries WHERE id = ?1", [id])?;
                changed = true;
            }
        }
        for entry in entries {
            changed |= tx.execute(
                "INSERT INTO time_entries
                     (id, since, until, customer, project, service, text, billable,
                      customer_id, project_id, subproject_id, service_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT (id) DO UPDATE SET
                     since = excluded.since, until = excluded.until,
                     customer = excluded.customer, project = excluded.project,
                     service = excluded.service, text = excluded.text,
                     billable = excluded.billable,
                     customer_id = excluded.customer_id,
                     project_id = excluded.project_id,
                     subproject_id = excluded.subproject_id,
                     service_id = excluded.service_id
                 WHERE (since, until, customer, project, service, text, billable,
                        customer_id, project_id, subproject_id, service_id)
                     IS NOT (excluded.since, excluded.until, excluded.customer,
                             excluded.project, excluded.service, excluded.text,
                             excluded.billable, excluded.customer_id,
                             excluded.project_id, excluded.subproject_id,
                             excluded.service_id)",
                params![
                    entry.id,
                    entry.since,
                    entry.until,
                    entry.customer,
                    entry.project,
                    entry.service,
                    entry.text,
                    entry.billable,
                    entry.customer_id,
                    entry.project_id,
                    entry.subproject_id,
                    entry.service_id
                ],
            )? > 0;
        }
    }
    Ok(changed)
}

/// [`Store::replace_time_customer_colors`] inside an open transaction.
fn replace_time_customer_colors_in(
    tx: &Transaction<'_>,
    customers: &[StoredTimeCustomerColor],
) -> Result<bool, StoreError> {
    let mut changed = false;
    for customer in customers {
        changed |= tx.execute(
            "INSERT INTO time_customer_colors
                 (customer_id, customer, clockodo_color)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (customer_id) DO UPDATE SET
                 customer = excluded.customer,
                 clockodo_color = excluded.clockodo_color
             WHERE (customer, clockodo_color)
                 IS NOT (excluded.customer, excluded.clockodo_color)",
            params![
                customer.customer_id,
                customer.customer,
                customer.clockodo_color
            ],
        )? > 0;
    }
    Ok(changed)
}

/// A cached Nonbusiness day (#600): one date of the connected login's
/// Clockodo nonbusiness calendar. A recurring one shares its `id` across
/// years, so `id` and `date` identify it together.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StoredNonbusinessDay {
    pub id: i64,
    /// A plain calendar date.
    pub date: String,
    pub name: String,
    pub half_day: bool,
}

fn stored_nonbusiness_day_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredNonbusinessDay> {
    Ok(StoredNonbusinessDay {
        id: row.get(0)?,
        date: row.get(1)?,
        name: row.get(2)?,
        half_day: row.get(3)?,
    })
}

/// Replaces the cached Nonbusiness days dated in `years` with `days`,
/// inside an open transaction. Returns whether anything changed.
fn replace_nonbusiness_days_in(
    tx: &Transaction<'_>,
    years: &[i64],
    days: &[StoredNonbusinessDay],
) -> Result<bool, StoreError> {
    let mut cached = BTreeSet::new();
    for year in years {
        let mut of_year = tx.prepare(
            "DELETE FROM nonbusiness_days WHERE evaluated_date BETWEEN ?1 AND ?2
             RETURNING id, evaluated_date, name, half_day",
        )?;
        let rows = of_year.query_map(
            [format!("{year:04}-01-01"), format!("{year:04}-12-31")],
            stored_nonbusiness_day_row,
        )?;
        for row in rows {
            cached.insert(row?);
        }
    }
    for day in days {
        tx.execute(
            "INSERT OR REPLACE INTO nonbusiness_days (id, evaluated_date, name, half_day)
             VALUES (?1, ?2, ?3, ?4)",
            params![day.id, day.date, day.name, day.half_day],
        )?;
    }
    Ok(cached != days.iter().cloned().collect())
}

/// One of a user's target-hour settings (#601), valid from `since` to
/// `until`, both included; without an `until` it has no end.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredTargetHours {
    pub id: i64,
    pub user_id: i64,
    /// A plain calendar date, as `until` is.
    pub since: String,
    pub until: Option<String>,
    pub schedule: TargetSchedule,
}

/// How a target-hour setting spreads its hours. Weekdays start on Monday.
#[derive(Clone, Debug, PartialEq)]
pub enum TargetSchedule {
    /// Each weekday's own hours.
    Weekly { hours: [f64; 7] },
    /// A month's hours, over the month's workdays.
    Monthly { target: f64, workdays: [bool; 7] },
}

/// The cached target-hour settings of every user, by id.
fn all_target_hours(conn: &Connection) -> Result<Vec<StoredTargetHours>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, user_id, date_since, date_until, monthly_target,
                monday, tuesday, wednesday, thursday, friday, saturday, sunday
         FROM target_hours ORDER BY id",
    )?;
    let rows = stmt
        .query_map([], |row| {
            let mut weekdays = [0.0; 7];
            for (day, value) in weekdays.iter_mut().enumerate() {
                *value = row.get(5 + day)?;
            }
            Ok(StoredTargetHours {
                id: row.get(0)?,
                user_id: row.get(1)?,
                since: row.get(2)?,
                until: row.get(3)?,
                schedule: match row.get(4)? {
                    Some(target) => TargetSchedule::Monthly {
                        target,
                        workdays: weekdays.map(|flag| flag != 0.0),
                    },
                    None => TargetSchedule::Weekly { hours: weekdays },
                },
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Replaces the cached target-hour settings with `rows`, inside an open
/// transaction. Returns whether anything changed.
fn replace_target_hours_in(
    tx: &Transaction<'_>,
    rows: &[StoredTargetHours],
) -> Result<bool, StoreError> {
    let cached = all_target_hours(tx)?;
    tx.execute("DELETE FROM target_hours", [])?;
    for row in rows {
        let (monthly_target, days) = match &row.schedule {
            TargetSchedule::Weekly { hours } => (None, *hours),
            TargetSchedule::Monthly { target, workdays } => {
                (Some(*target), workdays.map(|on| f64::from(u8::from(on))))
            }
        };
        tx.execute(
            "INSERT OR REPLACE INTO target_hours
             (id, user_id, date_since, date_until, monthly_target,
              monday, tuesday, wednesday, thursday, friday, saturday, sunday)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                row.id,
                row.user_id,
                row.since,
                row.until,
                monthly_target,
                days[0],
                days[1],
                days[2],
                days[3],
                days[4],
                days[5],
                days[6],
            ],
        )?;
    }
    Ok(cached != all_target_hours(tx)?)
}

/// [`Store::replace_absences`] inside an open transaction.
fn replace_absences_in(
    tx: &Transaction<'_>,
    years: &[i64],
    absences: &[StoredAbsence],
) -> Result<bool, StoreError> {
    let mut changed = false;
    for year in years {
        let mut stale = tx.prepare(
            "SELECT id FROM absences WHERE CAST(substr(date_since, 1, 4) AS INTEGER) = ?1",
        )?;
        let gone: Vec<i64> = stale
            .query_map([year], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        drop(stale);
        for id in gone {
            if !absences.iter().any(|absence| absence.id == id) {
                tx.execute("DELETE FROM absences WHERE id = ?1", [id])?;
                changed = true;
            }
        }
    }
    for absence in absences {
        changed |= upsert_absence(tx, absence)?;
    }
    Ok(changed)
}

impl Store {
    /// The connected Time tracker, if any.
    pub fn time_tracker(&self) -> Result<Option<StoredTimeTracker>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT email, user_id, user_name, needs_login, edit_lock, edit_lock_dyn
                 FROM time_tracker WHERE id = 1",
                [],
                |row| {
                    Ok(StoredTimeTracker {
                        email: row.get(0)?,
                        user_id: row.get(1)?,
                        user_name: row.get(2)?,
                        needs_login: row.get(3)?,
                        edit_lock: row.get(4)?,
                        edit_lock_dyn: row.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// Connects the Time tracker, replacing any connected before, and
    /// forgets cached Time entries and customer colors when `clear_entries`.
    /// Both commit only once `then` (storing its key) succeeds; its failure
    /// leaves the tracker and cache as they were.
    pub fn set_time_tracker_then<E: From<StoreError>>(
        &mut self,
        tracker: &StoredTimeTracker,
        clear_entries: bool,
        then: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        let tx = self.conn.transaction().map_err(StoreError::from)?;
        tx.execute(
            "INSERT OR REPLACE INTO time_tracker
                 (id, email, user_id, user_name, needs_login, edit_lock, edit_lock_dyn)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                tracker.email,
                tracker.user_id,
                tracker.user_name,
                tracker.needs_login,
                tracker.edit_lock,
                tracker.edit_lock_dyn
            ],
        )
        .map_err(StoreError::from)?;
        if clear_entries {
            tx.execute("DELETE FROM time_entries", [])
                .map_err(StoreError::from)?;
            tx.execute("DELETE FROM absences", [])
                .map_err(StoreError::from)?;
            tx.execute("DELETE FROM nonbusiness_days", [])
                .map_err(StoreError::from)?;
            tx.execute("DELETE FROM target_hours", [])
                .map_err(StoreError::from)?;
            tx.execute("DELETE FROM time_customer_colors", [])
                .map_err(StoreError::from)?;
            tx.execute("DELETE FROM time_customer_booking_preferences", [])
                .map_err(StoreError::from)?;
        }
        then()?;
        tx.commit().map_err(StoreError::from)?;
        Ok(())
    }

    pub fn set_time_tracker_needs_login(&self, needs_login: bool) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE time_tracker SET needs_login = ?1 WHERE id = 1",
            [needs_login],
        )?;
        Ok(())
    }

    /// Reconciles the connected tracker's edit lock with a fresh
    /// `/v4/users/me` read (#333): `None` is no news and keeps the stored
    /// value, so an API version that omits a field never clears a lock.
    /// Both columns are written together, and only when one differs.
    /// Says whether the row changed; no other column and no cache is
    /// touched.
    pub fn reconcile_time_tracker_edit_lock(
        &self,
        edit_lock: Option<&str>,
        edit_lock_dyn: Option<i64>,
    ) -> Result<bool, StoreError> {
        let Some(stored) = self.time_tracker()? else {
            return Ok(false);
        };
        let next_lock = edit_lock
            .map(str::to_owned)
            .or_else(|| stored.edit_lock.clone());
        let next_dyn = edit_lock_dyn.or(stored.edit_lock_dyn);
        if next_lock == stored.edit_lock && next_dyn == stored.edit_lock_dyn {
            return Ok(false);
        }
        self.conn.execute(
            "UPDATE time_tracker SET edit_lock = ?1, edit_lock_dyn = ?2 WHERE id = 1",
            params![next_lock, next_dyn],
        )?;
        Ok(true)
    }

    /// Forgets the Time tracker, and everything cached for it.
    pub fn remove_time_tracker(&mut self) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM time_tracker", [])?;
        tx.execute("DELETE FROM time_entries", [])?;
        tx.execute("DELETE FROM absences", [])?;
        tx.execute("DELETE FROM nonbusiness_days", [])?;
        tx.execute("DELETE FROM target_hours", [])?;
        tx.execute("DELETE FROM time_customer_colors", [])?;
        tx.execute("DELETE FROM time_customer_booking_preferences", [])?;
        tx.commit()?;
        Ok(())
    }

    /// Updates colors for customers Clockodo returned. Unlisted customers
    /// remain cached so historical Time entries keep their last-known color.
    pub fn replace_time_customer_colors(
        &mut self,
        customers: &[StoredTimeCustomerColor],
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let changed = replace_time_customer_colors_in(&tx, customers)?;
        tx.commit()?;
        Ok(changed)
    }

    /// The cached colors for all customers this Time tracker has returned,
    /// including inactive or subsequently removed customers.
    pub fn time_customer_colors(&self) -> Result<Vec<StoredTimeCustomerColor>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT customer_id, customer, clockodo_color, override_color
             FROM time_customer_colors ORDER BY customer COLLATE NOCASE, customer_id",
        )?;
        let customers = stmt
            .query_map([], |row| {
                Ok(StoredTimeCustomerColor {
                    customer_id: row.get(0)?,
                    customer: row.get(1)?,
                    clockodo_color: row.get(2)?,
                    override_color: row.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(customers)
    }

    /// Booking preferences for one Clockodo login, including saved values
    /// that are no longer available in the current picker lists.
    pub fn time_customer_booking_preferences(
        &self,
        user_id: i64,
    ) -> Result<Vec<StoredCustomerBookingPreference>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT user_id, customer_id, customer, project_default_set, project_id, project,
                    service_id, service, hidden_from_picker
             FROM time_customer_booking_preferences
             WHERE user_id = ?1
             ORDER BY customer COLLATE NOCASE, customer_id",
        )?;
        let preferences = stmt
            .query_map([user_id], |row| {
                Ok(StoredCustomerBookingPreference {
                    user_id: row.get(0)?,
                    customer_id: row.get(1)?,
                    customer: row.get(2)?,
                    project_default_set: row.get(3)?,
                    project_id: row.get(4)?,
                    project: row.get(5)?,
                    service_id: row.get(6)?,
                    service: row.get(7)?,
                    hidden_from_picker: row.get(8)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(preferences)
    }

    pub fn time_customer_booking_preference(
        &self,
        user_id: i64,
        customer_id: i64,
    ) -> Result<Option<StoredCustomerBookingPreference>, StoreError> {
        Ok(self
            .time_customer_booking_preferences(user_id)?
            .into_iter()
            .find(|preference| preference.customer_id == customer_id))
    }

    /// Sets one project's default. `None` is the explicit No project choice.
    pub fn set_time_customer_project_default(
        &self,
        user_id: i64,
        customer_id: i64,
        customer: &str,
        project_id: Option<i64>,
        project: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO time_customer_booking_preferences
                 (user_id, customer_id, customer, project_default_set, project_id, project)
             VALUES (?1, ?2, ?3, 1, ?4, ?5)
             ON CONFLICT (user_id, customer_id) DO UPDATE SET
                 customer = excluded.customer,
                 project_default_set = 1,
                 project_id = excluded.project_id,
                 project = excluded.project",
            params![user_id, customer_id, customer, project_id, project],
        )?;
        Ok(())
    }

    /// Clears the project default, restoring the normal stepper choice.
    pub fn clear_time_customer_project_default(
        &self,
        user_id: i64,
        customer_id: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE time_customer_booking_preferences
             SET project_default_set = 0, project_id = NULL, project = NULL
             WHERE user_id = ?1 AND customer_id = ?2",
            params![user_id, customer_id],
        )?;
        self.prune_time_customer_booking_preference(user_id, customer_id)
    }

    pub fn set_time_customer_service_default(
        &self,
        user_id: i64,
        customer_id: i64,
        customer: &str,
        service_id: i64,
        service: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO time_customer_booking_preferences
                 (user_id, customer_id, customer, service_id, service)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (user_id, customer_id) DO UPDATE SET
                 customer = excluded.customer,
                 service_id = excluded.service_id,
                 service = excluded.service",
            params![user_id, customer_id, customer, service_id, service],
        )?;
        Ok(())
    }

    pub fn clear_time_customer_service_default(
        &self,
        user_id: i64,
        customer_id: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE time_customer_booking_preferences
             SET service_id = NULL, service = NULL
             WHERE user_id = ?1 AND customer_id = ?2",
            params![user_id, customer_id],
        )?;
        self.prune_time_customer_booking_preference(user_id, customer_id)
    }

    pub fn set_time_customer_hidden_from_picker(
        &self,
        user_id: i64,
        customer_id: i64,
        customer: &str,
        hidden_from_picker: bool,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO time_customer_booking_preferences
                 (user_id, customer_id, customer, hidden_from_picker)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (user_id, customer_id) DO UPDATE SET
                 customer = excluded.customer,
                 hidden_from_picker = excluded.hidden_from_picker",
            params![user_id, customer_id, customer, hidden_from_picker],
        )?;
        self.prune_time_customer_booking_preference(user_id, customer_id)
    }

    fn prune_time_customer_booking_preference(
        &self,
        user_id: i64,
        customer_id: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM time_customer_booking_preferences
             WHERE user_id = ?1 AND customer_id = ?2
               AND project_default_set = 0 AND service_id IS NULL AND hidden_from_picker = 0",
            params![user_id, customer_id],
        )?;
        Ok(())
    }

    /// The effective color for one cached customer: local override first.
    pub fn effective_time_customer_color(
        &self,
        customer_id: Option<i64>,
    ) -> Result<Option<i64>, StoreError> {
        let Some(customer_id) = customer_id else {
            return Ok(None);
        };
        let color = self
            .conn
            .query_row(
                "SELECT coalesce(override_color, clockodo_color)
                 FROM time_customer_colors WHERE customer_id = ?1",
                [customer_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?;
        Ok(color.flatten())
    }

    /// Sets or clears a known customer's local color override.
    pub fn set_time_customer_color_override(
        &self,
        customer_id: i64,
        color: Option<i64>,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE time_customer_colors
             SET override_color = ?2
             WHERE customer_id = ?1 AND override_color IS NOT ?2",
            params![customer_id, color],
        )?;
        Ok(changed == 1)
    }

    /// Replaces the cache with what Clockodo answered for `window`: the
    /// answer is stored, and every cached entry starting in the window that
    /// it no longer holds is gone. Returns whether anything changed.
    pub fn replace_time_entries(
        &mut self,
        window: std::ops::Range<i64>,
        entries: &[StoredTimeEntry],
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let changed = replace_time_entries_in(&tx, window, entries)?;
        tx.commit()?;
        Ok(changed)
    }

    /// Replaces one Clockodo refresh's cached answers in one transaction:
    /// the Time entries for `window`, and the customer colors, Absences,
    /// Nonbusiness days and Target hours when the refresh read them, Absences
    /// and Nonbusiness days with the years read. A failed write leaves the
    /// cache as it was, so a refresh never commits part of its answer and
    /// then fails without announcing it (ADR 0007, #284). Returns whether
    /// anything changed.
    pub fn replace_time_tracker_cache(
        &mut self,
        window: std::ops::Range<i64>,
        entries: &[StoredTimeEntry],
        customers: Option<&[StoredTimeCustomerColor]>,
        absences: Option<(&[i64], &[StoredAbsence])>,
        nonbusiness_days: Option<(&[i64], &[StoredNonbusinessDay])>,
        target_hours: Option<&[StoredTargetHours]>,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let mut changed = replace_time_entries_in(&tx, window, entries)?;
        if let Some(customers) = customers {
            changed |= replace_time_customer_colors_in(&tx, customers)?;
        }
        if let Some((years, absences)) = absences {
            changed |= replace_absences_in(&tx, years, absences)?;
        }
        if let Some((years, days)) = nonbusiness_days {
            changed |= replace_nonbusiness_days_in(&tx, years, days)?;
        }
        if let Some(rows) = target_hours {
            changed |= replace_target_hours_in(&tx, rows)?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// The cached Time entries overlapping `from..to`, in time order.
    pub fn time_entries_overlapping(
        &self,
        from: i64,
        to: i64,
    ) -> Result<Vec<StoredTimeEntry>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, since, until, customer, project, service, text, billable,
                    customer_id, project_id, subproject_id, service_id
             FROM time_entries WHERE since < ?2 AND until > ?1 ORDER BY since, id",
        )?;
        let entries = stmt
            .query_map([from, to], |row| {
                Ok(StoredTimeEntry {
                    id: row.get(0)?,
                    since: row.get(1)?,
                    until: row.get(2)?,
                    customer: row.get(3)?,
                    project: row.get(4)?,
                    service: row.get(5)?,
                    text: row.get(6)?,
                    billable: row.get(7)?,
                    customer_id: row.get(8)?,
                    project_id: row.get(9)?,
                    subproject_id: row.get(10)?,
                    service_id: row.get(11)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(entries)
    }

    /// Replaces the cached Absences starting in `years` with what
    /// Clockodo answered for them: rows it no longer holds are gone.
    /// Returns whether anything changed.
    pub fn replace_absences(
        &mut self,
        years: &[i64],
        absences: &[StoredAbsence],
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let changed = replace_absences_in(&tx, years, absences)?;
        tx.commit()?;
        Ok(changed)
    }

    /// The cached Absences overlapping the plain dates `from..=to`, in
    /// start-date order. Dates compare lexicographically.
    pub fn absences_overlapping(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<StoredAbsence>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, date_since, date_until, type, status, half_day,
                    count_hours, sick_note, note, public_note, count_days
             FROM absences WHERE date_since <= ?2 AND date_until >= ?1
             ORDER BY date_since, id",
        )?;
        let absences = stmt
            .query_map(params![from, to], stored_absence_row)?
            .collect::<Result<_, _>>()?;
        Ok(absences)
    }

    /// The cached Nonbusiness days dated `from..=to`, by date, then name.
    pub fn nonbusiness_days_between(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<StoredNonbusinessDay>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, evaluated_date, name, half_day
             FROM nonbusiness_days WHERE evaluated_date BETWEEN ?1 AND ?2
             ORDER BY evaluated_date, name, id",
        )?;
        let days = stmt
            .query_map([from, to], stored_nonbusiness_day_row)?
            .collect::<Result<_, _>>()?;
        Ok(days)
    }

    /// The connected login's cached target-hour settings, by id: none
    /// without a Time tracker, and never another user's.
    pub fn target_hours(&self) -> Result<Vec<StoredTargetHours>, StoreError> {
        let Some(tracker) = self.time_tracker()? else {
            return Ok(Vec::new());
        };
        let mut rows = all_target_hours(&self.conn)?;
        rows.retain(|row| row.user_id == tracker.user_id);
        Ok(rows)
    }

    /// Records one Absence in the cache (#128): a booking Clockodo has
    /// confirmed joins the lane at once, like a Time entry does.
    pub fn record_absence(&mut self, absence: &StoredAbsence) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        upsert_absence(&tx, absence)?;
        tx.commit()?;
        Ok(())
    }

    /// Records a booking in one go: the new Time entry in the cache and,
    /// for an Event booking, `mapping` under the connected login and the
    /// Event's Leading Category `category`, replacing what was there (ADR 0020).
    /// Every successful booking also becomes the
    /// last-used Choice a manual booking starts from (#126).
    pub fn record_booking(
        &mut self,
        entry: &StoredTimeEntry,
        category: Option<&str>,
        mapping: &StoredMapping,
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO time_entries
                 (id, since, until, customer, project, service, text, billable,
                  customer_id, project_id, subproject_id, service_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                entry.id,
                entry.since,
                entry.until,
                entry.customer,
                entry.project,
                entry.service,
                entry.text,
                entry.billable,
                entry.customer_id,
                entry.project_id,
                entry.subproject_id,
                entry.service_id
            ],
        )?;
        let user_id: Option<i64> = tx
            .query_row("SELECT user_id FROM time_tracker WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()?;
        tx.execute(
            "INSERT OR REPLACE INTO last_used_choice
                 (singleton, customer_id, customer, project_id, project,
                  subproject_id, subproject, service_id, service, billable, user_id)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                mapping.customer_id,
                mapping.customer,
                mapping.project_id,
                mapping.project,
                mapping.subproject_id,
                mapping.subproject,
                mapping.service_id,
                mapping.service,
                mapping.billable,
                user_id
            ],
        )?;
        if let (Some(user_id), Some(category)) = (user_id, category) {
            tx.execute(
                "INSERT OR REPLACE INTO tracking_mappings
                     (user_id, category, customer_id, customer, project_id, project,
                      subproject_id, subproject, service_id, service, billable)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    user_id,
                    category,
                    mapping.customer_id,
                    mapping.customer,
                    mapping.project_id,
                    mapping.project,
                    mapping.subproject_id,
                    mapping.subproject,
                    mapping.service_id,
                    mapping.service,
                    mapping.billable
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Records an edited Time entry in the cache (#126). No Tracking
    /// mapping or last-used Choice is touched: editing is not booking.
    pub fn record_update(&mut self, entry: &StoredTimeEntry) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO time_entries
                 (id, since, until, customer, project, service, text, billable,
                  customer_id, project_id, subproject_id, service_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT (id) DO UPDATE SET
                 since = excluded.since, until = excluded.until,
                 customer = excluded.customer, project = excluded.project,
                 service = excluded.service, text = excluded.text,
                 billable = excluded.billable, customer_id = excluded.customer_id,
                 project_id = excluded.project_id,
                 subproject_id = excluded.subproject_id,
                 service_id = excluded.service_id",
            params![
                entry.id,
                entry.since,
                entry.until,
                entry.customer,
                entry.project,
                entry.service,
                entry.text,
                entry.billable,
                entry.customer_id,
                entry.project_id,
                entry.subproject_id,
                entry.service_id
            ],
        )?;
        Ok(())
    }

    /// The edit lock's first editable day, if a tracker is connected:
    /// fixed and rolling settings combined for today, recomputed on
    /// every read so a rolling boundary moves with the day (#126 review).
    pub fn edit_lock(&self) -> Result<Option<String>, StoreError> {
        Ok(match self.time_tracker()? {
            Some(tracker) => effective_edit_lock_of(&tracker),
            None => None,
        })
    }

    /// The connected login's Tracking mapping for `category`, matched
    /// ASCII case-insensitively; none while nothing is connected.
    pub fn tracking_mapping(&self, category: &str) -> Result<Option<StoredMapping>, StoreError> {
        let Some(tracker) = self.time_tracker()? else {
            return Ok(None);
        };
        Ok(self
            .conn
            .query_row(
                "SELECT customer_id, customer, project_id, project, subproject_id, subproject,
                        service_id, service, billable
                 FROM tracking_mappings WHERE user_id = ?1 AND category = ?2",
                params![tracker.user_id, category],
                choice_row,
            )
            .optional()?
            .map(StoredMapping::from))
    }

    /// The Choice of the most recent successful booking, if any (#126):
    /// only the connected user's own — another account's ids are
    /// meaningless here even where they collide numerically.
    pub fn last_used_choice(&self) -> Result<Option<StoredChoice>, StoreError> {
        let current = self.time_tracker()?.map(|tracker| tracker.user_id);
        let stored = self.conn.query_row(
            "SELECT customer_id, customer, project_id, project, subproject_id, subproject,
                    service_id, service, billable, user_id
             FROM last_used_choice WHERE singleton = 1",
            [],
            |row| Ok((choice_row(row)?, row.get::<_, Option<i64>>(9)?)),
        );
        Ok(match (stored.optional()?, current) {
            (Some((choice, Some(user))), Some(now)) if user == now => Some(choice),
            _ => None,
        })
    }

    /// Removes the cached Time entry `id`.
    pub fn remove_time_entry(&mut self, id: i64) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM time_entries WHERE id = ?1", [id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_write_that_fails_keeps_the_cache_it_had() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let entry = StoredTimeEntry {
            id: 1,
            since: 1,
            until: 2,
            customer: "Acme".into(),
            project: None,
            service: "Design".into(),
            text: None,
            billable: false,
            customer_id: Some(1),
            project_id: None,
            subproject_id: None,
            service_id: None,
        };
        let customer = StoredTimeCustomerColor {
            customer_id: 1,
            customer: "Acme".into(),
            clockodo_color: Some(3),
            override_color: None,
        };
        let absence = StoredAbsence {
            id: 1,
            since: "2026-01-05".into(),
            until: "2026-01-06".into(),
            absence_type: 1,
            status: 1,
            half_day: false,
            count_hours: None,
            sick_note: None,
            note: None,
            public_note: None,
            count_days: None,
        };
        // The answer of an earlier refresh.
        assert!(
            store
                .replace_time_tracker_cache(
                    0..10,
                    std::slice::from_ref(&entry),
                    Some(std::slice::from_ref(&customer)),
                    Some((&[2026], std::slice::from_ref(&absence))),
                    None,
                    None,
                )
                .unwrap()
        );
        let revised_entry = StoredTimeEntry {
            text: Some("Revised".into()),
            ..entry.clone()
        };
        let revised_customer = StoredTimeCustomerColor {
            clockodo_color: Some(4),
            ..customer.clone()
        };
        // A new Absence id, so the refusal below hits an insert.
        let revised_absence = StoredAbsence {
            id: 2,
            ..absence.clone()
        };
        // The last step of the next refresh refuses: the Time entries and
        // colors written before it in the same transaction must roll back,
        // and the earlier answer must survive untouched.
        store
            .conn
            .execute(
                "CREATE TRIGGER refuse_absences BEFORE INSERT ON absences
                 BEGIN SELECT RAISE(ABORT, 'refused'); END",
                [],
            )
            .unwrap();
        assert!(
            store
                .replace_time_tracker_cache(
                    0..10,
                    std::slice::from_ref(&revised_entry),
                    Some(std::slice::from_ref(&revised_customer)),
                    Some((&[2026], std::slice::from_ref(&revised_absence))),
                    None,
                    None,
                )
                .is_err()
        );
        assert_eq!(
            store.time_entries_overlapping(0, 10).unwrap(),
            vec![entry.clone()]
        );
        assert_eq!(
            store.time_customer_colors().unwrap(),
            vec![customer.clone()]
        );
        assert_eq!(
            store
                .absences_overlapping("2026-01-01", "2026-12-31")
                .unwrap(),
            vec![absence.clone()]
        );

        // Once the store accepts the write again, the whole new answer lands.
        store
            .conn
            .execute("DROP TRIGGER refuse_absences", [])
            .unwrap();
        assert!(
            store
                .replace_time_tracker_cache(
                    0..10,
                    std::slice::from_ref(&revised_entry),
                    Some(std::slice::from_ref(&revised_customer)),
                    Some((&[2026], std::slice::from_ref(&revised_absence))),
                    None,
                    None,
                )
                .unwrap()
        );
        assert_eq!(
            store.time_entries_overlapping(0, 10).unwrap(),
            vec![revised_entry]
        );
        assert_eq!(
            store.time_customer_colors().unwrap(),
            vec![revised_customer]
        );
        assert_eq!(
            store
                .absences_overlapping("2026-01-01", "2026-12-31")
                .unwrap(),
            vec![revised_absence]
        );
    }

    #[test]
    fn replacing_a_year_leaves_the_other_years_nonbusiness_days() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let day = |id, date: &str, name: &str| StoredNonbusinessDay {
            id,
            date: date.into(),
            name: name.into(),
            half_day: false,
        };
        let new_year = |date| day(1, date, "New Year");
        let mut replace = |years: &[i64], days: &[StoredNonbusinessDay]| {
            let changed = store
                .replace_time_tracker_cache(0..1, &[], None, None, Some((years, days)), None)
                .unwrap();
            let all = store
                .nonbusiness_days_between("2000-01-01", "2099-12-31")
                .unwrap();
            (changed, all)
        };
        let both = [
            new_year("2026-01-01"),
            day(2, "2026-12-31", "Eve"),
            new_year("2027-01-01"),
        ];
        assert_eq!(replace(&[2026, 2027], &both), (true, both.to_vec()));
        assert_eq!(replace(&[2026, 2027], &both), (false, both.to_vec()));
        // 2026 no longer holds the Eve; 2027 was not asked about.
        assert_eq!(
            replace(&[2026], &[new_year("2026-01-01")]),
            (true, vec![new_year("2026-01-01"), new_year("2027-01-01")])
        );
        // A rename alone is a change.
        let renamed = day(1, "2026-01-01", "Neujahr");
        assert_eq!(
            replace(&[2026], std::slice::from_ref(&renamed)),
            (true, vec![renamed, new_year("2027-01-01")])
        );
    }

    #[test]
    fn a_category_mapping_matches_case_insensitively_within_its_login() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let connect = |store: &mut Store, user_id: i64| {
            store
                .set_time_tracker_then::<StoreError>(
                    &StoredTimeTracker {
                        email: format!("{user_id}@example.org"),
                        user_id,
                        user_name: "Someone".into(),
                        needs_login: false,
                        edit_lock: None,
                        edit_lock_dyn: None,
                    },
                    false,
                    || Ok(()),
                )
                .unwrap();
        };
        let entry = |id| StoredTimeEntry {
            id,
            since: 1,
            until: 2,
            customer: "Acme".into(),
            project: None,
            service: "Design".into(),
            text: None,
            billable: false,
            customer_id: Some(1),
            project_id: None,
            subproject_id: None,
            service_id: Some(5),
        };
        let mapping = |customer_id| StoredMapping {
            customer_id,
            customer: "Acme".into(),
            project_id: None,
            project: None,
            subproject_id: None,
            subproject: None,
            service_id: 5,
            service: "Design".into(),
            billable: true,
        };
        assert_eq!(store.tracking_mapping("Work").unwrap(), None);

        connect(&mut store, 42);
        store
            .record_booking(&entry(1), Some("Work"), &mapping(1))
            .unwrap();
        assert_eq!(store.tracking_mapping("work").unwrap(), Some(mapping(1)));
        // One Category however it is spelled: the later booking replaces it.
        store
            .record_booking(&entry(2), Some("WORK"), &mapping(2))
            .unwrap();
        assert_eq!(store.tracking_mapping("Work").unwrap(), Some(mapping(2)));
        // A manual booking writes no mapping.
        store.record_booking(&entry(3), None, &mapping(3)).unwrap();
        assert_eq!(store.tracking_mapping("Work").unwrap(), Some(mapping(2)));

        connect(&mut store, 43);
        assert_eq!(store.tracking_mapping("Work").unwrap(), None);
        connect(&mut store, 42);
        assert_eq!(store.tracking_mapping("Work").unwrap(), Some(mapping(2)));
        store.remove_time_tracker().unwrap();
        assert_eq!(store.tracking_mapping("Work").unwrap(), None);
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn stored_mapping_and_choice_convert_both_ways() {
        let mapping = StoredMapping {
            customer_id: 1,
            customer: "Acme".into(),
            project_id: Some(10),
            project: Some("Web".into()),
            subproject_id: Some(20),
            subproject: Some("Sub".into()),
            service_id: 5,
            service: "Dev".into(),
            billable: true,
        };
        let choice = StoredChoice::from(&mapping);
        assert_eq!(choice.customer, "Acme");
        assert_eq!(choice.subproject.as_deref(), Some("Sub"));
        let back: StoredMapping = choice.into();
        assert_eq!(back, mapping);
    }

    #[test]
    fn effective_edit_lock_takes_the_more_restrictive_bound() {
        let today = jiff::civil::date(2026, 12, 20);
        assert_eq!(
            effective_edit_lock(Some("2026-12-10"), Some(5), today).as_deref(),
            Some("2026-12-16")
        );
        assert_eq!(
            effective_edit_lock(Some("2026-12-18"), Some(5), today).as_deref(),
            Some("2026-12-18")
        );
        assert_eq!(
            effective_edit_lock(None, Some(5), today).as_deref(),
            Some("2026-12-16")
        );
        assert_eq!(effective_edit_lock(Some(""), None, today), None);
    }
}
