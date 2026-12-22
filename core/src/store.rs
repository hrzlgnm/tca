// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The local store (ADR 0006): one SQLite file in the app-data dir.
//!
//! Each server resource's raw bytes are canonical, with its ETag beside
//! them. Occurrences are never materialized: every range query expands them
//! from `raw`.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fmt, fs, io,
    ops::Range,
    path::Path,
    sync::{Arc, Mutex},
};

use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::{
    account::account_addresses,
    ical::{CalendarReminder, ClockedReminder, EventResource, Occurrence, ParseError, When},
    intent::Intent,
};

/// Schema migrations, in order: the database's `user_version` counts how
/// many have run. Never edit one that has shipped; append a new one.
const MIGRATIONS: &[&str] = &[
    r#"
-- Account and Calendar ids cross to the UI, which can hold one past its
-- removal: AUTOINCREMENT keeps a removed id from naming a newer row.
CREATE TABLE accounts (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    base_url    TEXT NOT NULL,
    username    TEXT NOT NULL,
    label       TEXT NOT NULL,
    needs_login INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE calendars (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id   INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    href         TEXT NOT NULL,
    display_name TEXT NOT NULL,
    UNIQUE (account_id, href)
) STRICT;

CREATE TABLE calendar_sync (
    calendar_id    INTEGER PRIMARY KEY REFERENCES calendars (id) ON DELETE CASCADE,
    sync_token     TEXT,
    ctag           TEXT,
    last_reconcile INTEGER
) STRICT;

CREATE TABLE resources (
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
    href        TEXT NOT NULL,
    uid         TEXT NOT NULL,
    etag        TEXT,
    raw         BLOB NOT NULL,
    deleted_at  INTEGER,
    origin      TEXT NOT NULL DEFAULT 'server' CHECK (origin IN ('server', 'local')),
    version     INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (calendar_id, href)
) STRICT, WITHOUT ROWID;

CREATE INDEX resources_uid ON resources (calendar_id, uid);

CREATE TABLE pending_changes (
    seq              INTEGER PRIMARY KEY AUTOINCREMENT,
    calendar_id      INTEGER NOT NULL,
    href             TEXT NOT NULL,
    recurrence_id    TEXT NOT NULL,
    kind             TEXT NOT NULL,
    intent           TEXT NOT NULL,
    state            TEXT NOT NULL DEFAULT 'pending'
                     CHECK (state IN ('pending', 'conflict', 'reverted')),
    conflict_reason  TEXT,
    attempts         INTEGER NOT NULL DEFAULT 0,
    next_attempt_at  INTEGER,
    notice_dismissed INTEGER NOT NULL DEFAULT 0,
    revision         INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (calendar_id, href) REFERENCES resources (calendar_id, href) ON DELETE CASCADE
) STRICT;

CREATE INDEX pending_changes_target ON pending_changes (calendar_id, href);
"#,
    r#"
-- Legacy flag used by V1 Undo to refuse rollback after an unconfirmed
-- write. Retained for existing databases; the current runtime ignores it.
ALTER TABLE pending_changes ADD COLUMN write_uncertain INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
-- Legacy queue time used by the V1 Undo grace window (issue #110).
-- Retained for existing databases; the current sync path ignores it.
ALTER TABLE pending_changes ADD COLUMN queued_at_ms INTEGER;
"#,
    r#"
-- A deleted server Calendar is kept only when unsynced work makes removal
-- destructive. Gone Calendars are read-only and never pushed or pulled.
ALTER TABLE calendars ADD COLUMN gone INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
-- A Calendar whose DAV:current-user-privilege-set grants no write. Writable
-- until a sync or discovery says otherwise.
ALTER TABLE calendars ADD COLUMN read_only INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
-- A push has claimed this change. Set in begin_push before any request
-- goes out and cleared when the push's outcome is recorded (issue
-- #94): a leftover claim means the previous run died mid-push, so the
-- write may have landed unrecorded and discard stays blocked until a
-- later push settles the change.
ALTER TABLE pending_changes ADD COLUMN push_claimed_at_ms INTEGER;
"#,
    r#"
-- The one Time tracker (Clockodo). Its API key lives in the keyring.
CREATE TABLE time_tracker (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    email       TEXT NOT NULL,
    user_id     INTEGER NOT NULL,
    user_name   TEXT NOT NULL,
    needs_login INTEGER NOT NULL DEFAULT 0
);
"#,
    r#"
-- The connected Time tracker's Time entries, as last read: the lane shows
-- them offline. Times are Unix seconds, UTC.
CREATE TABLE time_entries (
    id       INTEGER PRIMARY KEY,
    since    INTEGER NOT NULL,
    until    INTEGER NOT NULL,
    customer TEXT NOT NULL,
    project  TEXT,
    service  TEXT NOT NULL,
    text     TEXT,
    billable INTEGER NOT NULL
);
CREATE INDEX time_entries_since ON time_entries (since);
"#,
    r#"
-- A Calendar's stored colour (issue #144). Existing rows are backfilled
-- from CALENDAR_COLORS in list order at open (backfill_calendar_colors),
-- so they keep the colours they had when colour came from position.
ALTER TABLE calendars ADD COLUMN color TEXT NOT NULL DEFAULT '';
"#,
    r#"
-- Tracking mappings: what an Event books as in the Time tracker, kept per
-- Clockodo login and Leading Category (ADR 0020), the Category matched
-- ASCII case-insensitively. Names are labels as of the last booking; ids
-- are the keys.
CREATE TABLE tracking_mappings (
    user_id       INTEGER NOT NULL,
    category      TEXT NOT NULL COLLATE NOCASE,
    customer_id   INTEGER NOT NULL,
    customer      TEXT NOT NULL,
    project_id    INTEGER,
    project       TEXT,
    subproject_id INTEGER,
    subproject    TEXT,
    service_id    INTEGER NOT NULL,
    service       TEXT NOT NULL,
    billable      INTEGER NOT NULL,
    PRIMARY KEY (user_id, category)
);
"#,
    r#"
-- Whether the user hid a Calendar from the week view (issue #145). A view
-- preference only: sync, Reminders and explicit pickers ignore it.
ALTER TABLE calendars ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
-- A Calendar switched off in Accounts (issue #155): dormant, with its
-- Events and unsynced changes held. Independent of hidden; gone clears it.
-- display_name_override is the local Display name shown instead of the
-- server name; NULL shows the server name. Never written to the server.
ALTER TABLE calendars ADD COLUMN disabled INTEGER NOT NULL DEFAULT 0;
ALTER TABLE calendars ADD COLUMN display_name_override TEXT;
"#,
    r#"
-- The most recent successful booking's Choice (issue #126), pre-filling
-- occurrence-free booking only. Always replaced, never keyed: Times and
-- text are not remembered, and it is not a Tracking mapping.
CREATE TABLE last_used_choice (
    singleton     INTEGER PRIMARY KEY CHECK (singleton = 1),
    customer_id   INTEGER NOT NULL,
    customer      TEXT NOT NULL,
    project_id    INTEGER,
    project       TEXT,
    subproject_id INTEGER,
    subproject    TEXT,
    service_id    INTEGER NOT NULL,
    service       TEXT NOT NULL,
    billable      INTEGER NOT NULL
);
"#,
    r#"
-- The last-used Choice belongs to one Clockodo user (#126 review):
-- another account's colliding ids must never pre-fill a booking.
-- Rows written before this column read back as no choice.
ALTER TABLE last_used_choice ADD COLUMN user_id INTEGER;
"#,
    r#"
-- Editing Time entries (#126): the ids each cached entry was booked
-- with, so the editor pre-fills from the entry itself; and the Time
-- tracker's edit lock as last read at connect, pre-flighted before
-- every write. Both nullable: rows cached before this migration have
-- no ids until the next refresh.
ALTER TABLE time_entries ADD COLUMN customer_id INTEGER;
ALTER TABLE time_entries ADD COLUMN project_id INTEGER;
ALTER TABLE time_entries ADD COLUMN subproject_id INTEGER;
ALTER TABLE time_entries ADD COLUMN service_id INTEGER;
ALTER TABLE time_tracker ADD COLUMN edit_lock TEXT;
"#,
    r#"
-- The rolling edit lock in days, raw (#126 review): its boundary moves
-- with the current day, so only the setting is stored and the first
-- editable day is recomputed on every read.
ALTER TABLE time_tracker ADD COLUMN edit_lock_dyn INTEGER;
"#,
    r#"
-- Clockodo's customer colors and tca-local overrides, keyed by customer id.
-- Customers absent from later lists stay cached for historical Time entries.
CREATE TABLE time_customer_colors (
    customer_id    INTEGER PRIMARY KEY,
    customer       TEXT NOT NULL,
    clockodo_color INTEGER CHECK (clockodo_color BETWEEN 1 AND 9),
    override_color INTEGER CHECK (override_color BETWEEN 1 AND 9)
) STRICT;
"#,
    r#"
-- Preserve existing overrides while allowing tagged 24-bit RGB colors.
CREATE TABLE time_customer_colors_new (
    customer_id    INTEGER PRIMARY KEY,
    customer       TEXT NOT NULL,
    clockodo_color INTEGER CHECK (clockodo_color BETWEEN 1 AND 9),
    override_color INTEGER CHECK (
        override_color BETWEEN 1 AND 9 OR override_color BETWEEN 16777216 AND 33554431
    )
) STRICT;
INSERT INTO time_customer_colors_new SELECT * FROM time_customer_colors;
DROP TABLE time_customer_colors;
ALTER TABLE time_customer_colors_new RENAME TO time_customer_colors;
"#,
    r#"
-- Local booking preferences, isolated to the connected Clockodo user.
-- project_default_set distinguishes no default from an explicit No project.
CREATE TABLE time_customer_booking_preferences (
    user_id               INTEGER NOT NULL,
    customer_id           INTEGER NOT NULL,
    customer              TEXT NOT NULL,
    project_default_set   INTEGER NOT NULL DEFAULT 0 CHECK (project_default_set IN (0, 1)),
    project_id            INTEGER,
    project               TEXT,
    service_id            INTEGER,
    service               TEXT,
    disabled              INTEGER NOT NULL DEFAULT 0 CHECK (disabled IN (0, 1)),
    PRIMARY KEY (user_id, customer_id),
    CHECK (project_default_set = 1 OR (project_id IS NULL AND project IS NULL)),
    CHECK (project_id IS NOT NULL OR project IS NULL),
    CHECK (service_id IS NOT NULL OR service IS NULL)
) STRICT, WITHOUT ROWID;
"#,
    r#"
-- Local Reminder actions. The server's VALARM bytes stay unchanged;
-- Dismiss and Snooze are per-tca acknowledgements only.
CREATE TABLE reminder_actions (
    calendar_id  INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
    uid          TEXT NOT NULL,
    recurrence_id TEXT NOT NULL DEFAULT '',
    trigger_at   INTEGER NOT NULL,
    action       TEXT NOT NULL CHECK (action IN ('fired', 'dismiss', 'snooze')),
    snooze_until INTEGER,
    PRIMARY KEY (calendar_id, uid, recurrence_id, trigger_at)
) STRICT;
"#,
    r#"
-- The user's addresses from the principal's calendar-user-address-set, as
-- a JSON array: the login is not always the address the server knows.
ALTER TABLE accounts ADD COLUMN user_addresses TEXT NOT NULL DEFAULT '[]';
"#,
    r#"
-- The Account's email address (issue #248). It was `label`, which read as
-- cosmetic while it is the user's identity for Invitations. Renamed in
-- place: every row keeps its value.
ALTER TABLE accounts RENAME COLUMN label TO email_address;
"#,
    r#"
-- A Customer preference only hides it from the booking pickers; "disabled"
-- read as a booking restriction it never was. Renamed in place: every row
-- keeps its value.
ALTER TABLE time_customer_booking_preferences RENAME COLUMN disabled TO hidden_from_picker;
"#,
    r#"
-- The connected Time tracker's own Absences, as last read (#128): the
-- lane shows them offline. Dates are plain calendar dates; `until` is
-- the resolved end (the start date for a single-day Absence).
CREATE TABLE absences (
    id           INTEGER PRIMARY KEY,
    date_since   TEXT NOT NULL,
    date_until   TEXT NOT NULL,
    type         INTEGER NOT NULL,
    status       INTEGER NOT NULL,
    half_day     INTEGER NOT NULL,
    count_hours  REAL,
    sick_note    INTEGER,
    note         TEXT,
    public_note  TEXT,
    count_days   REAL
);
CREATE INDEX absences_since ON absences (date_since);
"#,
    r#"
-- A Category's local display colour (#271): a preference of this machine,
-- never written back to a server. NOCASE: `Work` and `work` share one
-- colour, and the first configured spelling stays the stored one.
CREATE TABLE category_colors (
    name  TEXT PRIMARY KEY COLLATE NOCASE,
    color TEXT NOT NULL
) STRICT, WITHOUT ROWID;
"#,
    r#"
-- Whether the Account's principal offers CalDAV scheduling (RFC 6638),
-- probed once at setup from its schedule-inbox-URL and schedule-outbox-URL.
-- Without it a Reply could never reach the organizer: the UI disables it.
ALTER TABLE accounts ADD COLUMN scheduling_available INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
-- Whether the Account's server writes SCHEDULE-STATUS, learned from real
-- Replies (decision #22): NULL until one completes, 1 when a body carried
-- it, 0 when a completed Reply PUT+GET carried none. Self-correcting: any
-- later body with SCHEDULE-STATUS flips it back to 1.
ALTER TABLE accounts ADD COLUMN schedule_status_written INTEGER;
"#,
    r#"
-- Whether the principal's scheduling support was ever probed. Accounts
-- stored before the probe read as 0, so their next sync probes once
-- (refreshing addresses too) instead of disabling Replies forever.
ALTER TABLE accounts ADD COLUMN scheduling_probed INTEGER NOT NULL DEFAULT 0;
UPDATE accounts SET scheduling_probed = 1 WHERE scheduling_available = 1;
"#,
    r#"
-- A coarse search span per Event resource, in Unix seconds: no Occurrence
-- starts before span_first, none ends after span_last (NULL: no bound).
-- Occurrences stay expanded on demand (ADR 0006); this only lets a range
-- read skip resources that cannot reach its window. span_known = 0 means
-- "read it once": the next read parses the resource and fills it in.
ALTER TABLE resources ADD COLUMN span_known INTEGER NOT NULL DEFAULT 0;
ALTER TABLE resources ADD COLUMN span_first INTEGER;
ALTER TABLE resources ADD COLUMN span_last INTEGER;
-- Open-ended Events are searched by their first start, bounded ones by
-- their last end: one index each, so neither has to walk the other's rows.
CREATE INDEX resources_span_open ON resources (span_first)
    WHERE deleted_at IS NULL AND span_known = 1 AND span_last IS NULL;
CREATE INDEX resources_span_closed ON resources (span_last, span_first)
    WHERE deleted_at IS NULL AND span_known = 1 AND span_last IS NOT NULL;
-- Rows still to index, so a warm store does not scan every blob to find none.
CREATE INDEX resources_unindexed ON resources (calendar_id, href)
    WHERE deleted_at IS NULL AND span_known = 0;
-- Any new bytes may move the Event: forget the span, so the next read
-- refills it from the new raw. Filling the span itself does not touch raw.
CREATE TRIGGER resources_span_stale AFTER UPDATE OF raw ON resources
BEGIN
    UPDATE resources SET span_known = 0
     WHERE calendar_id = old.calendar_id AND href = old.href;
END;
"#,
    r#"
-- A derived index of Reminder firings (#265), so resolving due Reminders
-- costs what is due rather than expanding every stored Event. The raw bytes
-- stay canonical: rows here are a cache, stamped by resource version, and
-- dropped whenever raw changes. `reminder_zone` is the Display zone they
-- were expanded in; a query in another zone falls back to expansion.
ALTER TABLE resources ADD COLUMN reminder_known INTEGER NOT NULL DEFAULT 0;
ALTER TABLE resources ADD COLUMN reminder_has_alarms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE resources ADD COLUMN reminder_zone TEXT;
ALTER TABLE resources ADD COLUMN reminder_from INTEGER;
ALTER TABLE resources ADD COLUMN reminder_to INTEGER;
CREATE TABLE reminder_firings (
    calendar_id   INTEGER NOT NULL,
    href          TEXT NOT NULL,
    uid           TEXT NOT NULL,
    recurrence_id TEXT NOT NULL,
    trigger_at    INTEGER NOT NULL,
    start_at      INTEGER,
    end_at        INTEGER,
    title         TEXT NOT NULL,
    location      TEXT,
    cancelled     INTEGER NOT NULL,
    PRIMARY KEY (calendar_id, href, recurrence_id, trigger_at),
    FOREIGN KEY (calendar_id, href) REFERENCES resources (calendar_id, href) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX reminder_firings_at ON reminder_firings (trigger_at, uid);
CREATE INDEX reminder_firings_uid ON reminder_firings (calendar_id, uid, recurrence_id, trigger_at);
CREATE TRIGGER resources_reminder_stale AFTER UPDATE OF raw ON resources
BEGIN
    UPDATE resources SET reminder_known = 0
     WHERE calendar_id = old.calendar_id AND href = old.href;
    DELETE FROM reminder_firings
     WHERE calendar_id = old.calendar_id AND href = old.href;
END;
"#,
    r#"
-- The one default Calendar for new Events (#238): a singleton local
-- preference for this installation, never written to the server. The
-- reference cascades, so removing the Calendar (or its Account) clears it
-- and no stale id lingers.
CREATE TABLE default_calendar (
    singleton   INTEGER PRIMARY KEY CHECK (singleton = 1),
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE
) STRICT;
"#,
    r#"
-- The Reminder projection, finished (#328). `reminder_pending` is a
-- fingerprint of the Pending changes a resource's firings were built from:
-- a mismatch on read rebuilds that one resource, and any write to
-- `pending_changes` changes it, so no write path can miss it.
ALTER TABLE resources ADD COLUMN reminder_pending TEXT;
-- A Floating or All-day firing keeps wall-clock components: trigger_wall
-- says trigger_at is one, span_wall says what start_at/end_at are (0 an
-- instant, 1 a Floating wall clock, 2 All-day dates at midnight). A query
-- resolves them in the current Display zone, so a zone change rebuilds
-- nothing.
ALTER TABLE reminder_firings ADD COLUMN trigger_wall INTEGER NOT NULL DEFAULT 0;
ALTER TABLE reminder_firings ADD COLUMN span_wall INTEGER NOT NULL DEFAULT 0;
-- The projection's row layout changed meaning: it is a derived cache, so
-- drop it and let the next query rebuild. Raw bytes, Pending changes and
-- Reminder actions are untouched.
DELETE FROM reminder_firings;
UPDATE resources SET reminder_known = 0, reminder_has_alarms = 0,
    reminder_zone = NULL, reminder_from = NULL, reminder_to = NULL;
-- A query must find what needs rebuilding without reading every resource:
-- the few unbuilt or Pending-stamped rows, and the rows that can fire.
CREATE INDEX resources_reminder_check ON resources (calendar_id, href)
    WHERE deleted_at IS NULL AND (reminder_known = 0 OR reminder_pending IS NOT NULL);
CREATE INDEX resources_reminder_alarms ON resources (calendar_id, href)
    WHERE deleted_at IS NULL AND reminder_has_alarms = 1;
-- How far the projection reaches ahead as last built, so an aged one
-- falls back rather than answering short.
CREATE TABLE reminder_projection_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    built_at  INTEGER NOT NULL
) STRICT;
"#,
    r#"
-- Reminder expansion now keeps an Override quiet when the Primary's current
-- rule no longer generates its identity, so firings built by the old
-- expansion may name an Occurrence the calendar hides. The projection is a
-- derived cache (ADR 0015): drop it and let the next query rebuild.
DELETE FROM reminder_firings;
UPDATE resources SET reminder_known = 0, reminder_has_alarms = 0;
"#,
    r#"
-- A Calendar's Default Reminder for new Events (issue #290): minutes
-- before an Occurrence's start (negative after it, 0 at the start).
-- NULL means no default. A local preference, never written to the server.
ALTER TABLE calendars ADD COLUMN default_reminder INTEGER;
"#,
    r#"
-- Subscriptions (issue #366): a Calendar's source is exactly one of an
-- Account (a CalDAV collection) or a Subscription (a public URL and its
-- kind). SQLite can't relax NOT NULL in place, so the table is rebuilt;
-- ids, preferences and every child row keep their data. The AUTOINCREMENT
-- counter is carried over, so a removed id never names a newer row.
CREATE TABLE calendars_new (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id            INTEGER REFERENCES accounts (id) ON DELETE CASCADE,
    subscription_url      TEXT,
    subscription_kind     TEXT CHECK (subscription_kind IN ('feed', 'caldav')),
    href                  TEXT NOT NULL,
    display_name          TEXT NOT NULL,
    gone                  INTEGER NOT NULL DEFAULT 0,
    read_only             INTEGER NOT NULL DEFAULT 0,
    color                 TEXT NOT NULL DEFAULT '',
    hidden                INTEGER NOT NULL DEFAULT 0,
    disabled              INTEGER NOT NULL DEFAULT 0,
    display_name_override TEXT,
    default_reminder      INTEGER,
    UNIQUE (account_id, href),
    CHECK ((account_id IS NULL) <> (subscription_url IS NULL)),
    CHECK ((subscription_url IS NULL) = (subscription_kind IS NULL)),
    -- A Subscription's Calendar is always read-only.
    CHECK (subscription_url IS NULL OR read_only = 1)
) STRICT;
INSERT INTO calendars_new (id, account_id, href, display_name, gone, read_only, color,
                           hidden, disabled, display_name_override, default_reminder)
SELECT id, account_id, href, display_name, gone, read_only, color,
       hidden, disabled, display_name_override, default_reminder
  FROM calendars;
DELETE FROM sqlite_sequence WHERE name = 'calendars_new';
INSERT INTO sqlite_sequence (name, seq)
SELECT 'calendars_new', seq FROM sqlite_sequence WHERE name = 'calendars';
DROP TABLE calendars;
ALTER TABLE calendars_new RENAME TO calendars;
-- One Subscription per normalized URL.
CREATE UNIQUE INDEX calendars_subscription_url ON calendars (subscription_url)
    WHERE subscription_url IS NOT NULL;
-- A feed's HTTP validators, and every Subscription's last refresh outcome.
ALTER TABLE calendar_sync ADD COLUMN feed_etag TEXT;
ALTER TABLE calendar_sync ADD COLUMN feed_last_modified TEXT;
ALTER TABLE calendar_sync ADD COLUMN last_refresh INTEGER;
ALTER TABLE calendar_sync ADD COLUMN last_error TEXT;
"#,
    r#"
-- When a Reminder was recorded as shown, so one shown only through a
-- notification can still be listed after a restart (#374). NULL for any
-- other action, and for those shown before this was kept.
ALTER TABLE reminder_actions ADD COLUMN fired_at INTEGER;
"#,
    r#"
-- A Read-only Calendar's own Reminders (issue #375): kept on this machine,
-- never written to the source. Offsets are minutes from the start (timed)
-- or from an All-day Occurrence's midnight, NULL when off; silencing drops
-- the source's own VALARMs from the plan.
ALTER TABLE calendars ADD COLUMN calendar_reminder_timed INTEGER;
ALTER TABLE calendars ADD COLUMN calendar_reminder_all_day INTEGER;
ALTER TABLE calendars ADD COLUMN source_reminders_silenced INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
-- Whether Reminder notifications ask the desktop to play a sound (#554):
-- a singleton local preference of this installation, never written to a
-- server. No row means on, so an upgrade keeps sounding.
CREATE TABLE reminder_sound (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    enabled   INTEGER NOT NULL
) STRICT;
"#,
    r#"
-- The copy of an Invitation the user last saw, kept while a change to its
-- time or place by the organizer waits to be dismissed (issue #567). What
-- changed is derived from it; NULL when nothing waits.
ALTER TABLE resources ADD COLUMN last_seen_raw BLOB;
"#,
];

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

/// An Account's row. It holds no secrets: credentials live in the keyring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAccount {
    pub base_url: String,
    pub username: String,
    /// The user's email address: setup guarantees it, and Invitation
    /// identity falls back to it.
    pub email_address: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AccountId(i64);

impl AccountId {
    /// The id as an opaque number for the UI; [`AccountId::from_raw`] takes it back.
    pub fn raw(self) -> i64 {
        self.0
    }

    pub fn from_raw(raw: i64) -> Self {
        Self(raw)
    }
}

/// An Account as listed for the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredAccount {
    pub id: AccountId,
    pub account: NewAccount,
    /// The user's `mailto:` addresses from the principal's
    /// calendar-user-address-set, as the server wrote them and in its
    /// order: the first is primary.
    pub user_addresses: Vec<String>,
    /// The principal offers CalDAV scheduling, so a Reply can be delivered.
    pub scheduling_available: bool,
    /// Whether that was actually probed; an Account from before the probe is
    /// probed once on its next sync.
    pub scheduling_probed: bool,
    /// Whether the server writes `SCHEDULE-STATUS`; `None` until a completed
    /// Reply tells (decision #22).
    pub schedule_status_written: Option<bool>,
    pub calendars: u32,
    /// The server refused the stored login; the user has to log in again.
    pub needs_login: bool,
    /// Pending changes and Conflicts that removing the Account would lose.
    pub unsynced_changes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CalendarId(i64);

impl CalendarId {
    /// The id as an opaque number for the UI; [`CalendarId::from_raw`] takes it back.
    pub fn raw(self) -> i64 {
        self.0
    }

    pub fn from_raw(raw: i64) -> Self {
        Self(raw)
    }
}

/// The Calendar colour presets (issue #144), in assignment order. The
/// frontend mirrors them for its swatches; any opaque `#rrggbb` hex is a
/// valid stored colour (#279). Keep the two lists in sync.
pub const CALENDAR_COLORS: [&str; 7] = [
    "#6e56cf", "#0b8fd6", "#12a37f", "#d98a0b", "#d9473f", "#d63f8c", "#5a7d8f",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredReminderAction {
    pub calendar: CalendarId,
    pub uid: String,
    pub recurrence_id: String,
    pub trigger_at: i64,
    pub action: String,
    pub snooze_until: Option<i64>,
}

/// One materialised Reminder firing (#265): a derived row, rebuilt from the
/// Event's raw bytes and dropped when they change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredReminderFiring {
    pub calendar: CalendarId,
    pub href: String,
    pub uid: String,
    pub recurrence_id: String,
    pub trigger_at: i64,
    pub start_at: Option<i64>,
    pub end_at: Option<i64>,
    pub title: String,
    pub location: Option<String>,
    pub cancelled: bool,
}

/// A resource's Reminder-projection stamp, read before any raw bytes.
struct Meta {
    known: bool,
    /// The Pending-change fingerprint the firings were built from.
    pending: Option<String>,
}

/// What kind of public source a Subscription follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum SubscriptionKind {
    /// An iCalendar feed (`.ics`, `webcal://`).
    Feed,
    /// A public CalDAV collection.
    CalDav,
}

impl SubscriptionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Feed => "feed",
            Self::CalDav => "caldav",
        }
    }

    fn from_stored(text: &str) -> Option<Self> {
        match text {
            "feed" => Some(Self::Feed),
            "caldav" => Some(Self::CalDav),
            _ => None,
        }
    }
}

/// The Subscription that owns a Calendar: its normalized URL, its kind,
/// and how its last refresh went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredSubscription {
    /// The normalized URL, the Subscription's identity. A feed URL may be
    /// a secret capability: never logged or put in an error message.
    pub url: String,
    pub kind: SubscriptionKind,
    /// When a refresh last succeeded.
    pub last_refresh: Option<Timestamp>,
    /// Why the last refresh failed; `None` after a success.
    pub last_error: Option<String>,
}

/// A feed's HTTP validators, sent back on the next refresh.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeedValidators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// A Calendar, as stored: under one Account, or owned by one Subscription.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCalendar {
    pub id: CalendarId,
    /// The owning Account; `None` for a Subscription's Calendar.
    pub account: Option<AccountId>,
    /// The owning Subscription; `None` for an Account's Calendar.
    pub subscription: Option<StoredSubscription>,
    pub href: String,
    pub display_name: String,
    pub gone: bool,
    /// The server grants the user no write to it (a Read-only Calendar).
    pub read_only: bool,
    /// The Calendar's stored colour: an opaque `#rrggbb` hex value, one of
    /// [`CALENDAR_COLORS`] unless the user picked a custom one.
    pub color: String,
    /// The user hid it from the week view; a display preference only.
    pub hidden: bool,
    /// Switched off in Accounts: dormant (no sync, display, pickers or
    /// editing), with local Events and unsynced changes held.
    pub disabled: bool,
    /// The locally set Display name; `None` shows the server name.
    pub display_name_override: Option<String>,
    /// The Reminder offset new Events in this Calendar start with (#290),
    /// in minutes before the start; `None` means no default.
    pub default_reminder: Option<i64>,
    /// This Calendar's own Reminders for its Events (#375), applied only
    /// while it is read-only. A local preference, never written.
    pub calendar_reminder: CalendarReminder,
    /// The one default Calendar for new Events (#238); at most one
    /// Calendar of the whole store has it.
    pub is_default: bool,
}

impl StoredCalendar {
    /// The name to show wherever the Calendar is named: the local Display
    /// name when set, else the server-given name.
    pub fn effective_name(&self) -> &str {
        self.display_name_override
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.display_name)
    }

    /// The Calendar Reminders that apply to its Events: only a Read-only
    /// Calendar's (a Subscription's included) ever do.
    pub fn reminder_in_effect(&self) -> CalendarReminder {
        if self.read_only {
            self.calendar_reminder
        } else {
            CalendarReminder::default()
        }
    }
}

/// Where a Calendar's sync stands: the `sync-collection` token, the last
/// seen `getctag`, and when the full ETag reconcile last ran.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncState {
    pub sync_token: Option<String>,
    pub ctag: Option<String>,
    pub last_reconcile: Option<Timestamp>,
}

/// A resource as the server last gave it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCopy {
    pub etag: Option<String>,
    pub raw: Vec<u8>,
    /// The server no longer has it; kept only while something refers to it.
    pub deleted: bool,
    /// Composed locally and never confirmed by the server — tracked as
    /// provenance of its own, never inferred from a missing ETag: a
    /// server copy may carry none (Nextcloud drops it on rewrite).
    pub local: bool,
    /// Local generation of this row: bumped on every store of a server
    /// copy, so a settlement can tell "the same row again" from "a
    /// newer copy stored meanwhile" even when ETag and bytes are
    /// identical (a recreated resource with no ETag).
    pub version: u32,
}

/// What a Pending change edits: one resource, and within it one Occurrence
/// (its RECURRENCE-ID text as written in the resource) or, when
/// `recurrence_id` is empty, the whole Event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub calendar: CalendarId,
    pub href: String,
    pub recurrence_id: String,
}

/// A Pending change's place in the global order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChangeId(i64);

impl ChangeId {
    /// The id as an opaque number: its place in the global order, which
    /// a preserved descendant Create inherits from the Split that made it.
    pub fn raw(self) -> i64 {
        self.0
    }
}

/// What a push's claim on a Pending change found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushClaim {
    /// The push now owns the change until it records the outcome.
    Claimed,
    /// The change was discarded or settled since the push read it.
    Gone,
    /// Another push is sending it right now.
    Busy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeState {
    Pending,
    /// The change no longer applies to the server's copy; the user decides.
    Conflict(String),
    /// The Calendar became read-only, so the server copy stands again.
    Reverted,
}

/// A Pending change, in the order it was made.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingChange {
    pub id: ChangeId,
    pub target: Target,
    pub kind: String,
    /// The versioned intent (`v` field); its Rust type owns the schema.
    pub intent: serde_json::Value,
    pub state: ChangeState,
    /// How many pushes tried this change and failed without a verdict.
    pub attempts: u32,
    /// When the next push may try again; `None` for "as soon as possible".
    pub next_attempt_at: Option<Timestamp>,
    /// Bumped by every amendment (an offline Reply changing its mind).
    /// A push that lands the previous revision must not settle the new
    /// one: outcomes apply only to the revision that was sent.
    pub revision: u32,
    /// When a push claimed this change, while its outcome is still
    /// unrecorded (issue #94). Cleared as the outcome is recorded;
    /// a leftover from a dead run blocks discard until a push settles it.
    pub push_claimed_at: Option<Timestamp>,
}

/// How many of an Account's changes are in each state. Reverted ones count
/// until dismissed: their count is the notice a read-only Calendar leaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChangeCounts {
    pub pending: u32,
    pub conflict: u32,
    pub reverted: u32,
}

/// An Occurrence with the resource it was expanded from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredOccurrence {
    pub calendar: CalendarId,
    pub href: String,
    pub occurrence: Occurrence,
    /// A Pending change of this Event has not reached the server yet.
    pub pending: bool,
    /// A Conflict waits on this Event for the user to decide.
    pub conflict: bool,
}

/// One Event as the user sees it: its stored copy with its Pending changes
/// replayed over it (ADR 0006).
#[derive(Clone, Debug)]
pub struct LocalEvent {
    pub calendar: CalendarId,
    pub href: String,
    pub event: EventResource,
    /// A Pending change of this Event has not reached the server yet.
    pub pending: bool,
    /// A Conflict waits on this Event for the user to decide.
    pub conflict: bool,
    /// The copy the user last saw, when the organizer has since changed the
    /// Invitation's time, place or repeat (issue #567).
    pub last_seen: Option<EventResource>,
}

/// An organizer's change to an Invitation's time, place or repeat, as sync stored it.
#[derive(Clone, Debug)]
pub struct ArrivedChange {
    pub calendar: CalendarId,
    pub before: EventResource,
    pub now: EventResource,
}

pub struct Store {
    conn: Connection,
    /// Changes to Invitations not yet told in a notification (issue #567).
    /// In memory only: the stored last-seen copy keeps the card marked, so a
    /// crash loses no more than the notification.
    arrived: RefCell<Vec<ArrivedChange>>,
    /// The Events first stored since their Calendar's last finished sync, by
    /// UID: a Series cut off from one of these is as new as it is.
    first_copies: RefCell<HashSet<(CalendarId, String)>>,
    /// Pending changes a push has picked up and not yet recorded an
    /// outcome for (issue #80): discard refuses them, since the
    /// write may be on the wire. Kept in memory only, so a crash
    /// mid-push leaves no stale marker behind.
    /// Changes a push is sending, by the claim timestamp this push
    /// wrote — or `None` when the claim predates it (left by a crashed
    /// run): such an inherited claim is not this push's to clear.
    in_flight: RefCell<HashMap<ChangeId, Option<i64>>>,
    /// One lock per Calendar that sync runs hold while they push and pull
    /// it (issue #78), so overlapping runs take turns instead of storing
    /// an older fetched copy over a newer one.
    calendar_sync: RefCell<HashMap<CalendarId, Arc<Mutex<()>>>>,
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

/// A fetched copy, ready to store.
struct FetchedCopy {
    uid: String,
    /// What to keep as the user's last-seen copy.
    last_seen: Option<Vec<u8>>,
    arrived: Option<ArrivedChange>,
}

impl FetchedCopy {
    fn upsert(
        &self,
        conn: &Connection,
        calendar: CalendarId,
        href: &str,
        etag: Option<&str>,
        raw: &[u8],
    ) -> Result<(), StoreError> {
        conn.execute(
            "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin, last_seen_raw)
             VALUES (?1, ?2, ?3, ?4, ?5, 'server', ?6)
             ON CONFLICT (calendar_id, href) DO UPDATE
             SET uid = excluded.uid, etag = excluded.etag, raw = excluded.raw,
                 deleted_at = NULL, origin = 'server',
                 version = resources.version + 1,
                 last_seen_raw = excluded.last_seen_raw",
            params![calendar.0, href, self.uid, etag, raw, self.last_seen],
        )?;
        Ok(())
    }
}

impl Store {
    /// Opens the store at `path`, creating it (and its directory) if
    /// missing, and migrates it to this binary's schema.
    pub fn open(path: &Path) -> Result<Self, OpenError> {
        Self::open_with(path, MIGRATIONS)
    }

    fn open_with(path: &Path, migrations: &[&str]) -> Result<Self, OpenError> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        create_private(path)?;
        let mut conn = Connection::open(path)?;
        // Nothing may write to the file before it is known to be ours and
        // readable: a store we cannot read is refused, never wiped.
        check_integrity(&conn)?;
        let found = user_version(&conn)?;
        if found > migrations.len() {
            return Err(OpenError::NewerSchema {
                found,
                supported: migrations.len(),
            });
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // The bundled SQLite turns foreign keys on by default.
        conn.pragma_update(None, "foreign_keys", false)?;
        if found > 0 && found < migrations.len() {
            back_up(&conn, path, found)?;
        }
        migrate(&mut conn, migrations)?;
        backfill_calendar_colors(&mut conn)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(Self {
            conn,
            arrived: RefCell::default(),
            first_copies: RefCell::default(),
            in_flight: RefCell::default(),
            calendar_sync: RefCell::default(),
        })
    }

    pub fn add_account(&self, account: &NewAccount) -> Result<AccountId, StoreError> {
        self.conn.execute(
            "INSERT INTO accounts (base_url, username, email_address) VALUES (?1, ?2, ?3)",
            params![account.base_url, account.username, account.email_address],
        )?;
        Ok(AccountId(self.conn.last_insert_rowid()))
    }

    /// Saves an Account with its Calendars (`(href, display name,
    /// read-only)`) at once.
    pub fn add_account_with_calendars(
        &mut self,
        account: &NewAccount,
        calendars: &[(&str, &str, bool)],
    ) -> Result<AccountId, StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO accounts (base_url, username, email_address) VALUES (?1, ?2, ?3)",
            params![account.base_url, account.username, account.email_address],
        )?;
        let id = tx.last_insert_rowid();
        for (href, display_name, read_only) in calendars {
            let color = first_unused_color(&tx)?;
            tx.execute(
                "INSERT INTO calendars (account_id, href, display_name, read_only, color)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, href, display_name, read_only, color],
            )?;
        }
        tx.commit()?;
        Ok(AccountId(id))
    }

    pub fn find_account(
        &self,
        base_url: &str,
        username: &str,
    ) -> Result<Option<AccountId>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM accounts WHERE base_url = ?1 AND username = ?2",
                params![base_url, username],
                |row| row.get(0).map(AccountId),
            )
            .optional()?)
    }

    pub fn account(&self, id: AccountId) -> Result<Option<NewAccount>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT base_url, username, email_address FROM accounts WHERE id = ?1",
                params![id.0],
                |row| {
                    Ok(NewAccount {
                        base_url: row.get(0)?,
                        username: row.get(1)?,
                        email_address: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Every Account, oldest first.
    pub fn accounts(&self) -> Result<Vec<StoredAccount>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.base_url, a.username, a.email_address, a.needs_login,
                    (SELECT count(*) FROM calendars c WHERE c.account_id = a.id),
                    (SELECT count(*) FROM pending_changes p
                       JOIN calendars c ON c.id = p.calendar_id
                      WHERE c.account_id = a.id AND p.state IN ('pending', 'conflict')),
                    a.user_addresses, a.scheduling_available, a.schedule_status_written,
                    a.scheduling_probed
               FROM accounts a ORDER BY a.id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredAccount {
                id: AccountId(row.get(0)?),
                account: NewAccount {
                    base_url: row.get(1)?,
                    username: row.get(2)?,
                    email_address: row.get(3)?,
                },
                needs_login: row.get(4)?,
                calendars: row.get(5)?,
                unsynced_changes: row.get(6)?,
                user_addresses: addresses(row.get(7)?),
                scheduling_available: row.get(8)?,
                schedule_status_written: row.get(9)?,
                scheduling_probed: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stores the user's addresses from the principal's
    /// calendar-user-address-set.
    pub fn set_account_user_addresses(
        &self,
        id: AccountId,
        addresses: &[String],
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE accounts SET user_addresses = ?2 WHERE id = ?1",
            params![id.0, serde_json::to_string(addresses)?],
        )?;
        Ok(())
    }

    /// Stores whether the principal offers CalDAV scheduling.
    pub fn set_account_scheduling(&self, id: AccountId, available: bool) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE accounts SET scheduling_available = ?2, scheduling_probed = 1
              WHERE id = ?1",
            params![id.0, available],
        )?;
        Ok(())
    }

    /// Learns whether the Account's server writes `SCHEDULE-STATUS` from a
    /// completed Reply's body (decision #22); the latest Reply wins.
    pub fn set_account_schedule_status_written(
        &self,
        id: AccountId,
        written: bool,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE accounts SET schedule_status_written = ?2 WHERE id = ?1",
            params![id.0, written],
        )?;
        Ok(())
    }

    /// The user's addresses stored for an Account, as the principal named
    /// them; empty until discovery stored any.
    pub fn account_user_addresses(&self, id: AccountId) -> Result<Vec<String>, StoreError> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT user_addresses FROM accounts WHERE id = ?1",
                params![id.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(text.map(addresses).unwrap_or_default())
    }

    pub fn set_needs_login(&self, id: AccountId, needs_login: bool) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE accounts SET needs_login = ?2 WHERE id = ?1",
            params![id.0, needs_login],
        )?;
        Ok(())
    }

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

    /// Forgets the Time tracker, its cached Time entries and customer colors.
    pub fn remove_time_tracker(&mut self) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM time_tracker", [])?;
        tx.execute("DELETE FROM time_entries", [])?;
        tx.execute("DELETE FROM absences", [])?;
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
    /// the Time entries for `window`, the customer colors and the Absences
    /// for `years` when the refresh read them. A failed write leaves the
    /// cache as it was, so a refresh never commits part of its answer and
    /// then fails without announcing it (ADR 0007, #284). Returns whether
    /// anything changed.
    pub fn replace_time_tracker_cache(
        &mut self,
        window: std::ops::Range<i64>,
        entries: &[StoredTimeEntry],
        customers: Option<&[StoredTimeCustomerColor]>,
        years: &[i64],
        absences: Option<&[StoredAbsence]>,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let mut changed = replace_time_entries_in(&tx, window, entries)?;
        if let Some(customers) = customers {
            changed |= replace_time_customer_colors_in(&tx, customers)?;
        }
        if let Some(absences) = absences {
            changed |= replace_absences_in(&tx, years, absences)?;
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

    /// Removes an Account with everything stored for it, unsynced changes included.
    pub fn remove_account(&mut self, id: AccountId) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM accounts WHERE id = ?1", params![id.0])?;
        Ok(())
    }

    pub fn add_calendar(
        &self,
        account: AccountId,
        href: &str,
        display_name: &str,
    ) -> Result<CalendarId, StoreError> {
        self.conn.execute(
            "INSERT INTO calendars (account_id, href, display_name, color)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                account.0,
                href,
                display_name,
                first_unused_color(&self.conn)?
            ],
        )?;
        Ok(CalendarId(self.conn.last_insert_rowid()))
    }

    /// Refreshes one discovered Calendar: matching href, renaming an existing
    /// row in place, or inserting a new selected Calendar. The selected state
    /// lives in the existing UI preference seam; a new row is selected by
    /// default because list reads include every stored Event Calendar.
    pub fn refresh_calendar(
        &self,
        account: AccountId,
        href: &str,
        display_name: &str,
        read_only: bool,
    ) -> Result<CalendarId, StoreError> {
        // A read-only change and the re-projection it requires commit together.
        let tx = self.conn.unchecked_transaction()?;
        let existing = tx
            .query_row(
                "SELECT id, read_only FROM calendars WHERE account_id = ?1 AND href = ?2",
                params![account.0, href],
                |row| Ok((CalendarId(row.get(0)?), row.get::<_, bool>(1)?)),
            )
            .optional()?;
        if let Some((id, was_read_only)) = existing {
            tx.execute(
                "UPDATE calendars SET display_name = ?3, gone = 0, read_only = ?4
                 WHERE id = ?1 AND account_id = ?2",
                params![id.0, account.0, display_name, read_only],
            )?;
            // Its own Reminders apply only while it is read-only.
            if was_read_only != read_only {
                Self::invalidate_reminder_projection(&tx, id)?;
            }
            tx.commit()?;
            return Ok(id);
        }
        tx.execute(
            "INSERT INTO calendars (account_id, href, display_name, read_only, color)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                account.0,
                href,
                display_name,
                read_only,
                first_unused_color(&tx)?
            ],
        )?;
        let id = CalendarId(tx.last_insert_rowid());
        tx.commit()?;
        Ok(id)
    }

    /// Marks a Calendar gone and every Pending change or Conflict in it as a
    /// `calendar-gone` Conflict. The Calendar and its resources stay visible.
    pub fn mark_calendar_gone(&mut self, calendar: CalendarId) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        // `gone` supersedes `disabled`: a dormant Calendar discovered
        // deleted on re-enable loses the flag; the tombstone takes over.
        tx.execute(
            "UPDATE calendars SET gone = 1, disabled = 0 WHERE id = ?1",
            [calendar.0],
        )?;
        tx.execute(
            "UPDATE pending_changes
             SET state = 'conflict', conflict_reason = 'calendar-gone', next_attempt_at = NULL
             WHERE calendar_id = ?1 AND state IN ('pending', 'conflict')",
            [calendar.0],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Removes a gone Calendar and all of its resources/sync state in one
    /// transaction. Refuses live Calendars.
    pub(crate) fn remove_calendar(&mut self, calendar: CalendarId) -> Result<bool, StoreError> {
        let existed = self
            .conn
            .execute("DELETE FROM calendars WHERE id = ?1", [calendar.0])?;
        Ok(existed == 1)
    }

    pub fn is_calendar_gone(&self, calendar: CalendarId) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT gone FROM calendars WHERE id = ?1",
                [calendar.0],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn remove_gone_calendar(&mut self, calendar: CalendarId) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let gone: bool = tx
            .query_row(
                "SELECT gone FROM calendars WHERE id = ?1",
                [calendar.0],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false);
        if !gone {
            return Ok(false);
        }
        let has_unsynced: bool = tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM pending_changes
                 WHERE calendar_id = ?1 AND state IN ('pending', 'conflict')
             )",
            [calendar.0],
            |row| row.get(0),
        )?;
        if has_unsynced {
            return Ok(false);
        }
        tx.execute("DELETE FROM calendars WHERE id = ?1", [calendar.0])?;
        tx.commit()?;
        Ok(true)
    }

    /// One Calendar, or `None` once it was removed.
    pub fn calendar(&self, calendar: CalendarId) -> Result<Option<StoredCalendar>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {CALENDAR_COLUMNS} FROM calendars WHERE id = ?1"),
                [calendar.0],
                calendar_from_row,
            )
            .optional()?)
    }

    /// Records whether the server lets the user write to a Calendar.
    /// Returns whether the flag changed. A Read-only Calendar applies its
    /// own Reminders, so a real change re-projects them.
    pub fn set_calendar_read_only(
        &self,
        calendar: CalendarId,
        read_only: bool,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            // A Subscription's Calendar is read-only by being one.
            "UPDATE calendars SET read_only = ?2
             WHERE id = ?1 AND read_only <> ?2 AND subscription_url IS NULL",
            params![calendar.0, read_only],
        )?;
        if changed == 1 {
            Self::invalidate_reminder_projection(&tx, calendar)?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Sets a Calendar's stored colour (the user picked it in the legend).
    /// Returns whether the colour changed.
    pub fn set_calendar_color(
        &self,
        calendar: CalendarId,
        color: &str,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE calendars SET color = ?2 WHERE id = ?1 AND color <> ?2",
            params![calendar.0, color],
        )?;
        Ok(changed == 1)
    }

    /// Every configured Category colour, sorted by name case-insensitively.
    pub fn category_colors(&self) -> Result<Vec<(String, String)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, color FROM category_colors ORDER BY name COLLATE NOCASE")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Sets a Category's colour, keeping the spelling first configured: the
    /// key is case-insensitive, Unicode included, even though SQLite's
    /// NOCASE folds ASCII only. Returns whether anything changed.
    pub fn set_category_color(&self, name: &str, color: &str) -> Result<bool, StoreError> {
        let key = self
            .category_color_spelling(name)?
            .unwrap_or_else(|| name.to_owned());
        let changed = self.conn.execute(
            "INSERT INTO category_colors (name, color) VALUES (?1, ?2)
             ON CONFLICT (name) DO UPDATE SET color = excluded.color
             WHERE color <> excluded.color",
            params![key, color],
        )?;
        Ok(changed == 1)
    }

    /// Clears a Category's colour, whatever spelling it was stored under.
    /// Returns whether one was configured.
    pub fn clear_category_color(&self, name: &str) -> Result<bool, StoreError> {
        let matching = self.category_color_spellings(name)?;
        let mut changed = false;
        for spelling in matching {
            changed |= self
                .conn
                .execute("DELETE FROM category_colors WHERE name = ?1", [spelling])?
                == 1;
        }
        Ok(changed)
    }

    /// The stored spelling of the first colour row naming `name`, Unicode
    /// case aside.
    fn category_color_spelling(&self, name: &str) -> Result<Option<String>, StoreError> {
        Ok(self.category_color_spellings(name)?.into_iter().next())
    }

    /// Every stored spelling naming `name`, Unicode case aside.
    fn category_color_spellings(&self, name: &str) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT name FROM category_colors")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let wanted = name.to_lowercase();
        let mut found = Vec::new();
        for row in rows {
            let spelling = row?;
            if spelling.to_lowercase() == wanted {
                found.push(spelling);
            }
        }
        Ok(found)
    }

    /// Distinct Categories across every stored Event resource, sorted
    /// case-insensitively with the first spelling kept.
    pub fn known_categories(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT raw FROM resources WHERE deleted_at IS NULL")?;
        let mut rows = stmt.query([])?;
        let mut found: Vec<String> = Vec::new();
        while let Some(row) = rows.next()? {
            let Ok(event) = EventResource::parse(row.get_ref(0)?.as_blob()?) else {
                continue;
            };
            for category in event.all_categories() {
                if !found
                    .iter()
                    .any(|seen| seen.to_lowercase() == category.to_lowercase())
                {
                    found.push(category);
                }
            }
        }
        found.sort_by_key(|category| category.to_lowercase());
        Ok(found)
    }

    /// Hides a Calendar from the week view, or shows it again.
    /// Returns whether the choice changed.
    pub fn set_calendar_hidden(
        &self,
        calendar: CalendarId,
        hidden: bool,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE calendars SET hidden = ?2 WHERE id = ?1 AND hidden <> ?2",
            params![calendar.0, hidden],
        )?;
        Ok(changed == 1)
    }

    /// Switches a Calendar off (dormant) or back on. Independent of
    /// `hidden`. Returns whether the choice changed.
    pub fn set_calendar_disabled(
        &self,
        calendar: CalendarId,
        disabled: bool,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE calendars SET disabled = ?2 WHERE id = ?1 AND disabled <> ?2",
            params![calendar.0, disabled],
        )?;
        Ok(changed == 1)
    }

    /// Sets the local Display name shown instead of the server name;
    /// `None` (or an empty name) clears the override. A local display
    /// preference: never written to the server. Returns whether it changed.
    pub fn set_calendar_display_name(
        &self,
        calendar: CalendarId,
        display_name: Option<&str>,
    ) -> Result<bool, StoreError> {
        let name = display_name.filter(|name| !name.is_empty());
        let changed = self.conn.execute(
            "UPDATE calendars SET display_name_override = ?2
             WHERE id = ?1 AND display_name_override IS NOT ?2",
            params![calendar.0, name],
        )?;
        Ok(changed == 1)
    }

    /// Sets the Reminder offset new Events in this Calendar start with;
    /// `None` clears it. A local preference: never written to the server.
    /// Returns whether it changed.
    pub fn set_calendar_default_reminder(
        &self,
        calendar: CalendarId,
        default_reminder: Option<i64>,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE calendars SET default_reminder = ?2
             WHERE id = ?1 AND default_reminder IS NOT ?2",
            params![calendar.0, default_reminder],
        )?;
        Ok(changed == 1)
    }

    /// Sets a Read-only Calendar's own Reminders (#375); `None` offsets turn
    /// one off. A local preference: never written to the source. Returns
    /// whether anything changed, re-projecting the Calendar's Reminders when
    /// it did.
    pub fn set_calendar_reminder(
        &self,
        calendar: CalendarId,
        reminder: CalendarReminder,
    ) -> Result<bool, StoreError> {
        // The setting and the cache invalidation it requires commit together:
        // a half-applied save would leave stale firings no retry could fix.
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE calendars
                SET calendar_reminder_timed = ?2,
                    calendar_reminder_all_day = ?3,
                    source_reminders_silenced = ?4
              WHERE id = ?1
                AND (calendar_reminder_timed IS NOT ?2
                  OR calendar_reminder_all_day IS NOT ?3
                  OR source_reminders_silenced <> ?4)",
            params![
                calendar.0,
                reminder.timed,
                reminder.all_day,
                i64::from(reminder.silenced)
            ],
        )?;
        if changed == 1 {
            Self::invalidate_reminder_projection(&tx, calendar)?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Forgets a Calendar's projected Reminder firings, so the next query
    /// rebuilds them from the current settings (ADR 0015: a derived cache).
    fn invalidate_reminder_projection(
        conn: &Connection,
        calendar: CalendarId,
    ) -> Result<(), StoreError> {
        conn.execute(
            "UPDATE resources SET reminder_known = 0 WHERE calendar_id = ?1",
            [calendar.0],
        )?;
        conn.execute(
            "DELETE FROM reminder_firings WHERE calendar_id = ?1",
            [calendar.0],
        )?;
        Ok(())
    }

    /// Makes one Calendar the default for new Events, replacing any
    /// previous one: the singleton row is the whole preference. A local
    /// choice, never written to the server. Returns whether it changed.
    pub fn set_calendar_default(&self, calendar: CalendarId) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "INSERT INTO default_calendar (singleton, calendar_id) VALUES (1, ?1)
             ON CONFLICT (singleton) DO UPDATE SET calendar_id = excluded.calendar_id
             WHERE calendar_id <> excluded.calendar_id",
            [calendar.0],
        )?;
        Ok(changed == 1)
    }

    /// Whether Reminder notifications ask the desktop for a sound (#554).
    /// A singleton local preference: no row means on, so an upgrade keeps
    /// sounding.
    pub fn reminder_sound(&self) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT enabled FROM reminder_sound WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(true))
    }

    /// Turns Reminder sounds on or off, returning whether the stored value
    /// changed. A local preference, never written to the server.
    pub fn set_reminder_sound(&self, enabled: bool) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "INSERT INTO reminder_sound (singleton, enabled) VALUES (1, ?1)
             ON CONFLICT (singleton) DO UPDATE SET enabled = excluded.enabled
             WHERE enabled <> excluded.enabled",
            [enabled],
        )?;
        Ok(changed == 1)
    }

    /// Saves a new Subscription with its one read-only Calendar, named
    /// `display_name` by its source and `display_name_override` locally.
    /// `None` when that URL is already subscribed.
    pub fn add_subscription(
        &mut self,
        url: &str,
        kind: SubscriptionKind,
        display_name: &str,
        display_name_override: Option<&str>,
    ) -> Result<Option<CalendarId>, StoreError> {
        let tx = self.conn.transaction()?;
        let id = insert_subscription(&tx, url, kind, display_name, display_name_override)?;
        tx.commit()?;
        Ok(id)
    }

    /// Saves a new feed Subscription together with its first snapshot and
    /// a successful refresh at `now`, in one transaction: a failure leaves
    /// no row behind and the URL free. `None` when that URL is already
    /// subscribed.
    pub fn add_feed_subscription(
        &mut self,
        url: &str,
        display_name: &str,
        display_name_override: Option<&str>,
        snapshot: &FeedRows<'_>,
        now: Timestamp,
    ) -> Result<Option<CalendarId>, StoreError> {
        let tx = self.conn.transaction()?;
        let Some(id) = insert_subscription(
            &tx,
            url,
            SubscriptionKind::Feed,
            display_name,
            display_name_override,
        )?
        else {
            return Ok(None);
        };
        write_feed_snapshot(&tx, id, snapshot)?;
        write_subscription_refresh(&tx, id, now, None)?;
        tx.commit()?;
        Ok(Some(id))
    }

    /// The Calendar of the Subscription to `url` (normalized), if any.
    pub fn subscription_calendar(&self, url: &str) -> Result<Option<CalendarId>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM calendars WHERE subscription_url = ?1",
                [url],
                |row| row.get(0).map(CalendarId),
            )
            .optional()?)
    }

    /// Removes a Subscription: its Calendar, resources, sync state and
    /// display preferences, in one statement. Whether it existed.
    pub fn remove_subscription(&mut self, calendar: CalendarId) -> Result<bool, StoreError> {
        let removed = self.conn.execute(
            "DELETE FROM calendars WHERE id = ?1 AND subscription_url IS NOT NULL",
            [calendar.0],
        )?;
        Ok(removed == 1)
    }

    /// Updates the name a Subscription's source publishes; the local
    /// Display name override is left alone, and so is a Disabled
    /// Subscription, whose next refresh after re-enabling brings the name.
    pub fn set_subscription_name(
        &self,
        calendar: CalendarId,
        name: &str,
    ) -> Result<(), StoreError> {
        write_subscription_name(&self.conn, calendar, name)
    }

    /// The validators a feed answered with last time.
    pub fn feed_validators(&self, calendar: CalendarId) -> Result<FeedValidators, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT feed_etag, feed_last_modified FROM calendar_sync WHERE calendar_id = ?1",
                [calendar.0],
                |row| {
                    Ok(FeedValidators {
                        etag: row.get(0)?,
                        last_modified: row.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Records how a Subscription refresh ended: a success stamps `now`
    /// and clears the error, a failure keeps the last success and records
    /// why.
    pub fn record_subscription_refresh(
        &self,
        calendar: CalendarId,
        now: Timestamp,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        write_subscription_refresh(&self.conn, calendar, now, error)
    }

    /// Applies one feed snapshot to a Subscription's Calendar in one
    /// transaction: each `(href, raw)` is stored when its bytes changed, and
    /// when the snapshot is `complete` every stored resource it no longer
    /// names is forgotten. An incomplete snapshot only merges. The
    /// validators, and the `name` the feed publishes if any, are saved
    /// with it: a later 304 never replays them. A Disabled Calendar is
    /// left as it is. Returns `(changed, removed)`.
    pub fn apply_feed_snapshot(
        &mut self,
        calendar: CalendarId,
        resources: &[(String, String, Vec<u8>)],
        complete: bool,
        validators: &FeedValidators,
        name: Option<&str>,
    ) -> Result<(u32, u32), StoreError> {
        let tx = self.conn.transaction()?;
        // Checked under this lock: a refresh that was in flight when the
        // Subscription was Disabled leaves the dormant Calendar as it is.
        let feed: bool = tx
            .query_row(
                "SELECT subscription_kind = 'feed' AND NOT disabled FROM calendars WHERE id = ?1",
                [calendar.0],
                |row| row.get::<_, Option<bool>>(0),
            )
            .optional()?
            .flatten()
            .unwrap_or(false);
        if !feed {
            return Ok((0, 0));
        }
        let counts = write_feed_snapshot(
            &tx,
            calendar,
            &FeedRows {
                resources,
                complete,
                validators,
            },
        )?;
        if let Some(name) = name {
            write_subscription_name(&tx, calendar, name)?;
        }
        tx.commit()?;
        Ok(counts)
    }

    /// Every Calendar of one Account, oldest first.
    pub fn calendars(&self, account: AccountId) -> Result<Vec<StoredCalendar>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CALENDAR_COLUMNS} FROM calendars WHERE account_id = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map([account.0], calendar_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every Calendar of every Account, oldest first.
    pub fn all_calendars(&self) -> Result<Vec<StoredCalendar>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CALENDAR_COLUMNS} FROM calendars ORDER BY id"
        ))?;
        let rows = stmt.query_map([], calendar_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records a local Dismiss or Snooze for one Reminder identity, or
    /// that it was shown (`fired`), stamped with when.
    pub fn set_reminder_action(
        &self,
        calendar: CalendarId,
        uid: &str,
        recurrence_id: &str,
        trigger_at: i64,
        action: &str,
        snooze_until: Option<i64>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO reminder_actions
             (calendar_id, uid, recurrence_id, trigger_at, action, snooze_until, fired_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, CASE WHEN ?5 = 'fired' THEN unixepoch() END)
             ON CONFLICT (calendar_id, uid, recurrence_id, trigger_at)
             DO UPDATE SET action = excluded.action, snooze_until = excluded.snooze_until,
                           fired_at = excluded.fired_at",
            params![
                calendar.raw(),
                uid,
                recurrence_id,
                trigger_at,
                action,
                snooze_until,
            ],
        )?;
        Ok(())
    }

    /// Forgets the action recorded for one Reminder identity, if any.
    pub fn clear_reminder_action(
        &self,
        calendar: CalendarId,
        uid: &str,
        recurrence_id: &str,
        trigger_at: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM reminder_actions
             WHERE calendar_id = ?1 AND uid = ?2 AND recurrence_id = ?3
               AND trigger_at = ?4",
            params![calendar.raw(), uid, recurrence_id, trigger_at],
        )?;
        Ok(())
    }

    /// All locally recorded Reminder actions.
    pub fn reminder_actions(&self) -> Result<Vec<StoredReminderAction>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT calendar_id, uid, recurrence_id, trigger_at, action, snooze_until
             FROM reminder_actions",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredReminderAction {
                calendar: CalendarId::from_raw(row.get(0)?),
                uid: row.get(1)?,
                recurrence_id: row.get(2)?,
                trigger_at: row.get(3)?,
                action: row.get(4)?,
                snooze_until: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The Reminders recorded as shown at or after `since` (Unix seconds),
    /// newest first, each with when it was shown.
    pub fn reminders_fired_since(
        &self,
        since: i64,
    ) -> Result<Vec<(StoredReminderAction, i64)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT calendar_id, uid, recurrence_id, trigger_at, action, snooze_until, fired_at
             FROM reminder_actions
             WHERE action = 'fired' AND fired_at >= ?1
             ORDER BY fired_at DESC, trigger_at DESC",
        )?;
        let rows = stmt.query_map([since], |row| {
            Ok((
                StoredReminderAction {
                    calendar: CalendarId::from_raw(row.get(0)?),
                    uid: row.get(1)?,
                    recurrence_id: row.get(2)?,
                    trigger_at: row.get(3)?,
                    action: row.get(4)?,
                    snooze_until: row.get(5)?,
                },
                row.get(6)?,
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every Calendar holding a live copy of the Event `uid`, `extra`
    /// included: one Reminder shown for them all is settled in each.
    pub fn calendars_holding(
        &self,
        uid: &str,
        extra: CalendarId,
    ) -> Result<Vec<CalendarId>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT ?2 UNION
             SELECT calendar_id FROM resources WHERE uid = ?1 AND deleted_at IS NULL
             ORDER BY 1",
        )?;
        let rows = stmt.query_map(params![uid, extra.raw()], |row| {
            Ok(CalendarId::from_raw(row.get(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records `action` for one Reminder in every Calendar holding a live
    /// copy of its Event, and in `calendar`, in one statement: the copies
    /// are one Reminder, so none is left behind.
    pub fn set_reminder_action_for_copies(
        &self,
        calendar: CalendarId,
        uid: &str,
        recurrence_id: &str,
        trigger_at: i64,
        action: &str,
        snooze_until: Option<i64>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO reminder_actions
             (calendar_id, uid, recurrence_id, trigger_at, action, snooze_until, fired_at)
             SELECT copy, ?2, ?3, ?4, ?5, ?6, CASE WHEN ?5 = 'fired' THEN unixepoch() END
             FROM (
                 SELECT ?1 AS copy UNION
                 SELECT calendar_id FROM resources WHERE uid = ?2 AND deleted_at IS NULL
             ) WHERE true
             ON CONFLICT (calendar_id, uid, recurrence_id, trigger_at)
             DO UPDATE SET action = excluded.action, snooze_until = excluded.snooze_until,
                           fired_at = excluded.fired_at",
            params![
                calendar.raw(),
                uid,
                recurrence_id,
                trigger_at,
                action,
                snooze_until,
            ],
        )?;
        Ok(())
    }

    /// The recorded action for one Reminder identity, if any.
    pub fn reminder_action(
        &self,
        calendar: CalendarId,
        uid: &str,
        recurrence_id: &str,
        trigger_at: i64,
    ) -> Result<Option<StoredReminderAction>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT calendar_id, uid, recurrence_id, trigger_at, action, snooze_until
                 FROM reminder_actions
                 WHERE calendar_id = ?1 AND uid = ?2 AND recurrence_id = ?3
                   AND trigger_at = ?4",
                params![calendar.raw(), uid, recurrence_id, trigger_at],
                |row| {
                    Ok(StoredReminderAction {
                        calendar: CalendarId::from_raw(row.get(0)?),
                        uid: row.get(1)?,
                        recurrence_id: row.get(2)?,
                        trigger_at: row.get(3)?,
                        action: row.get(4)?,
                        snooze_until: row.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// The local view of one resource, addressed as the store holds it.
    pub fn local_event_at(
        &self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<Option<LocalEvent>, StoreError> {
        Ok(self
            .local_events_where(
                "deleted_at IS NULL AND calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
            )?
            .into_iter()
            .next())
    }

    /// Due Reminder firings in `[from, to)` from the derived projection
    /// (#265), or `None` when it cannot answer exactly and the caller must
    /// expand Events instead. It never answers partially: a window outside
    /// the materialised horizon falls back. Missing or stale per-Event
    /// projections are built first, and Floating and All-day firings are
    /// resolved in `display` at query time, so neither a Pending change nor
    /// a Display-zone change costs a whole-store rebuild (#328).
    pub fn reminder_projection(
        &self,
        from: Timestamp,
        to: Timestamp,
        display: &TimeZone,
    ) -> Result<Option<Vec<StoredReminderFiring>>, StoreError> {
        let now = Timestamp::now().as_second();
        if from.as_second() < now.saturating_sub(REMINDER_RETENTION)
            || to.as_second() > now.saturating_add(REMINDER_HORIZON)
        {
            return Ok(None);
        }
        // Every row is materialised over one shared window, `built_at`'s.
        // A query past its future edge cannot be answered from the rows, so
        // move the window forward and rebuild the Events that can fire: no
        // answer goes out until every one of them is rebuilt, and an idle
        // store recovers instead of degrading to expansion forever.
        let mut built_at: Option<i64> = self
            .conn
            .query_row(
                "SELECT built_at FROM reminder_projection_state WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if built_at.is_none_or(|built| to.as_second() > built.saturating_add(REMINDER_HORIZON)) {
            built_at = Some(now);
            self.conn.execute(
                "INSERT INTO reminder_projection_state (singleton, built_at) VALUES (1, ?1)
                 ON CONFLICT (singleton) DO UPDATE SET built_at = excluded.built_at",
                [now],
            )?;
            self.conn.execute(
                "UPDATE resources SET reminder_known = 0
                  WHERE deleted_at IS NULL AND reminder_known = 1
                    AND (reminder_has_alarms = 1
                      OR calendar_id IN (
                          SELECT id FROM calendars
                           WHERE read_only = 1
                             AND (calendar_reminder_timed IS NOT NULL
                               OR calendar_reminder_all_day IS NOT NULL)))",
                [],
            )?;
        }
        let window_from =
            Timestamp::from_second(built_at.unwrap_or(now).saturating_sub(REMINDER_RETENTION))
                .unwrap_or(Timestamp::MIN);
        let window_to =
            Timestamp::from_second(built_at.unwrap_or(now).saturating_add(REMINDER_HORIZON))
                .unwrap_or(Timestamp::MAX);

        // Pending changes are not a reason to give up: each resource's stamp
        // records the changes its firings were built from, so only the ones
        // whose local view moved are rebuilt (#328).
        let stamps = pending_stamps(&self.pending_changes()?);
        let needs = self.reminder_needs(&stamps, REMINDER_BUILD_BUDGET)?;

        // A bounded slice per read: a rebuild must not hold the store for
        // the whole projection. The caller falls back to expansion and the
        // next tick continues from the rows stamped here.
        let mut locals = Vec::new();
        let mut unreadable = Vec::new();
        for (calendar, href) in needs {
            match self.local_event_at(calendar, &href)? {
                Some(local) => locals.push(local),
                // The expansion path skips bytes the parser rejects, so this
                // resource can produce nothing either: stamp it that way
                // rather than letting it disable the projection forever.
                None => unreadable.push((calendar, href)),
            }
        }
        if !locals.is_empty() || !unreadable.is_empty() {
            let tx = self.conn.unchecked_transaction()?;
            for (calendar, href) in unreadable {
                tx.execute(
                    "DELETE FROM reminder_firings WHERE calendar_id = ?1 AND href = ?2",
                    params![calendar.0, href],
                )?;
                tx.execute(
                    "UPDATE resources
                        SET reminder_known = 1, reminder_has_alarms = 0,
                            reminder_pending = ?3
                      WHERE calendar_id = ?1 AND href = ?2 AND deleted_at IS NULL",
                    params![calendar.0, href, stamps.get(&(calendar.0, href.clone())),],
                )?;
            }
            for local in &locals {
                self.build_reminder_rows(
                    &tx,
                    local,
                    window_from,
                    window_to,
                    stamps
                        .get(&(local.calendar.0, local.href.clone()))
                        .map(String::as_str),
                    display,
                )?;
            }
            tx.commit()?;
        }
        // A resource that could not be read or rebuilt leaves the answer
        // incomplete: expand instead, never return part of it.
        if !self.reminder_needs(&stamps, 1)?.is_empty() {
            return Ok(None);
        }

        let slack = REMINDER_CLOCK_SLACK;
        let mut stmt = self.conn.prepare(
            "SELECT f.calendar_id, f.href, f.uid, f.recurrence_id, f.trigger_at,
                    f.start_at, f.end_at, f.title, f.location, f.cancelled,
                    f.trigger_wall, f.span_wall
               FROM reminder_firings f
               JOIN resources r ON r.calendar_id = f.calendar_id AND r.href = f.href
              WHERE r.deleted_at IS NULL
                AND ((f.trigger_wall = 0 AND f.trigger_at >= ?1 AND f.trigger_at < ?2)
                  OR (f.trigger_wall = 1 AND f.trigger_at >= ?3 AND f.trigger_at < ?4))",
        )?;
        let mut rows = stmt.query(params![
            from.as_second(),
            to.as_second(),
            from.as_second().saturating_sub(slack),
            to.as_second().saturating_add(slack)
        ])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let trigger_at: i64 = row.get(4)?;
            let trigger_at = match row.get::<_, i64>(10)? {
                0 => trigger_at,
                _ => match crate::ical::resolve_wall(display, trigger_at) {
                    Some(at) => at,
                    // A wall clock this zone cannot place is no firing in
                    // this window; the expansion path would skip it too.
                    None => continue,
                },
            };
            if trigger_at < from.as_second() || trigger_at >= to.as_second() {
                continue;
            }
            let span_wall = row.get::<_, i64>(11)?;
            found.push(StoredReminderFiring {
                calendar: CalendarId::from_raw(row.get(0)?),
                href: row.get(1)?,
                uid: row.get(2)?,
                recurrence_id: row.get(3)?,
                trigger_at,
                start_at: resolve_span(display, row.get(5)?, span_wall),
                end_at: resolve_span(display, row.get(6)?, span_wall),
                title: row.get(7)?,
                location: row.get(8)?,
                cancelled: row.get::<_, i64>(9)? != 0,
            });
        }
        // Wall rows were searched widened, so their resolved order is not
        // the index's: sort the merged answer.
        found.sort_by(|a, b| {
            a.trigger_at
                .cmp(&b.trigger_at)
                .then_with(|| a.uid.cmp(&b.uid))
        });
        Ok(Some(found))
    }

    /// The resources whose projection is stale: unbuilt ones, ones stamped
    /// from other Pending changes, and ones a Pending change newly names.
    /// Reads only the small dirty set, never every resource (#328), and at
    /// most `limit` of it so a rebuild stays bounded.
    fn reminder_needs(
        &self,
        stamps: &HashMap<(i64, String), String>,
        limit: usize,
    ) -> Result<Vec<(CalendarId, String)>, StoreError> {
        let mut needs = Vec::new();
        let mut seen: HashSet<(i64, String)> = HashSet::new();
        let mut stmt = self.conn.prepare(
            "SELECT calendar_id, href, reminder_known, reminder_pending
               FROM resources
              WHERE deleted_at IS NULL AND (reminder_known = 0 OR reminder_pending IS NOT NULL)",
        )?;
        let mut rows = stmt.query([])?;
        while needs.len() < limit {
            let Some(row) = rows.next()? else {
                break;
            };
            let calendar: i64 = row.get(0)?;
            let href: String = row.get(1)?;
            let one = Meta {
                known: row.get::<_, i64>(2)? != 0,
                pending: row.get(3)?,
            };
            seen.insert((calendar, href.clone()));
            if reminder_stale(
                &one,
                stamps.get(&(calendar, href.clone())).map(String::as_str),
            ) {
                needs.push((CalendarId::from_raw(calendar), href));
            }
        }
        // A change queued on a resource that had none: its stamp just
        // appeared, so the dirty index above does not know the row yet.
        for (calendar, href) in stamps.keys() {
            if needs.len() >= limit {
                break;
            }
            if seen.contains(&(*calendar, href.clone())) {
                continue;
            }
            let one: Option<Meta> = self
                .conn
                .query_row(
                    "SELECT reminder_known, reminder_pending FROM resources
                      WHERE deleted_at IS NULL AND calendar_id = ?1 AND href = ?2",
                    params![calendar, href],
                    |row| {
                        Ok(Meta {
                            known: row.get::<_, i64>(0)? != 0,
                            pending: row.get(1)?,
                        })
                    },
                )
                .optional()?;
            if let Some(one) = one
                && reminder_stale(
                    &one,
                    stamps.get(&(*calendar, href.clone())).map(String::as_str),
                )
            {
                needs.push((CalendarId::from_raw(*calendar), href.clone()));
            }
        }
        Ok(needs)
    }

    /// Rebuilds one resource's firing rows over `[from, to)` and stamps it.
    fn build_reminder_rows(
        &self,
        tx: &Transaction<'_>,
        local: &LocalEvent,
        from: Timestamp,
        to: Timestamp,
        pending: Option<&str>,
        display: &TimeZone,
    ) -> Result<(), StoreError> {
        tx.execute(
            "DELETE FROM reminder_firings WHERE calendar_id = ?1 AND href = ?2",
            params![local.calendar.0, local.href],
        )?;
        // A Read-only Calendar's own Reminder stands in for its Events'
        // alarms, or replaces them when the source's are silenced (#375).
        let calendar = self
            .calendar(local.calendar)?
            .map(|calendar| calendar.reminder_in_effect())
            .unwrap_or_default();
        let has_alarms = local.event.has_alarms();
        // Whether anything can fire: the source's alarms unless silenced,
        // or the Calendar's Reminder for a kind that has an offset.
        let may_fire = (has_alarms && !calendar.silenced) || calendar.is_set();
        if may_fire {
            // One expansion of the Occurrences gives every firing its span
            // and clock. A firing can precede its Occurrence, so look wider
            // than the firing window: the same year the fallback search uses.
            let reach = jiff::SignedDuration::from_secs(366 * 86_400);
            let span_from = from.saturating_sub(reach).unwrap_or(Timestamp::MIN);
            let span_to = to.saturating_add(reach).unwrap_or(Timestamp::MAX);
            let mut spans: HashMap<String, OccurrenceInfo> = HashMap::new();
            for one in local.event.placed(span_from..span_to, display) {
                let Some(info) = occurrence_info(&one, display) else {
                    continue;
                };
                let key = one
                    .recurrence_id
                    .as_deref()
                    .unwrap_or_default()
                    .trim_end_matches('Z')
                    .to_owned();
                // `reminders` spells a timed midnight Occurrence as a bare
                // date; `placed` keeps its full date-time identity.
                if key.len() > 8
                    && key.as_bytes().get(8) == Some(&b'T')
                    && key.get(9..).is_some_and(|time| time.starts_with("000000"))
                {
                    spans.insert(key[..8].to_owned(), info.clone());
                }
                spans.insert(key, info);
            }
            // A trigger can precede its Occurrence by more than the span
            // expansion reaches. The identity itself names the date, so one
            // narrow expansion around it finds the Occurrence.
            let info_for = |identity: &str| -> Option<OccurrenceInfo> {
                if let Some(info) = spans.get(identity) {
                    return Some(info.clone());
                }
                let date = identity.get(..8)?;
                let year = date.get(0..4)?.parse().ok()?;
                let month = date.get(4..6)?.parse().ok()?;
                let day = date.get(6..8)?.parse().ok()?;
                let at = jiff::civil::Date::new(year, month, day)
                    .ok()?
                    .to_zoned_datetime(TimeZone::UTC)
                    .ok()?
                    .timestamp()
                    .as_second();
                let from = Timestamp::from_second(at.saturating_sub(3 * 86_400)).ok()?;
                let to = Timestamp::from_second(at.saturating_add(3 * 86_400)).ok()?;
                local
                    .event
                    .placed(from..to, display)
                    .into_iter()
                    .find_map(|one| {
                        let key = one
                            .recurrence_id
                            .as_deref()
                            .unwrap_or_default()
                            .trim_end_matches('Z')
                            .to_owned();
                        let matches = key == identity
                            || (identity.len() == 8
                                && key.starts_with(identity)
                                && key.get(9..).is_some_and(|time| time.starts_with("000000")));
                        matches.then(|| occurrence_info(&one, display)).flatten()
                    })
            };
            // Wall firings are kept widened by the most a zone can move a
            // clock: one outside this window here may be inside it in the
            // zone a later query resolves them in. Fixed instants are kept
            // only inside the window.
            let slack = jiff::SignedDuration::from_secs(REMINDER_CLOCK_SLACK);
            let wide_from = from.saturating_sub(slack).unwrap_or(Timestamp::MIN);
            let wide_to = to.saturating_add(slack).unwrap_or(Timestamp::MAX);
            for clocked in
                local
                    .event
                    .reminders_with_calendar_clocked(wide_from..wide_to, display, calendar)
            {
                let ClockedReminder { reminder, wall } = clocked;
                if wall.is_none() && (reminder.at < from || reminder.at >= to) {
                    continue;
                }
                let recurrence_id = reminder.recurrence_id.clone().unwrap_or_default();
                let written = recurrence_id.trim_end_matches('Z');
                // A midnight timed Occurrence is spelled date-only by
                // `reminders`; Overrides are keyed by the full date-time.
                let identity = if written.len() == 8 {
                    spans
                        .keys()
                        .find(|key| {
                            key.len() > 8
                                && key.starts_with(written)
                                && key.get(9..).is_some_and(|time| time.starts_with("000000"))
                        })
                        .map_or(written, String::as_str)
                } else {
                    written
                };
                let (span, span_wall) = match info_for(identity) {
                    Some(OccurrenceInfo {
                        span: Some(span),
                        wall,
                    }) => (Some(span), wall),
                    _ if recurrence_id.is_empty() => (local.event.times(), 0),
                    _ => (None, 0),
                };
                tx.execute(
                    "INSERT OR REPLACE INTO reminder_firings
                     (calendar_id, href, uid, recurrence_id, trigger_at, trigger_wall,
                      start_at, end_at, span_wall, title, location, cancelled)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        local.calendar.0,
                        local.href,
                        local.event.uid(),
                        recurrence_id,
                        wall.unwrap_or(reminder.at.as_second()),
                        i64::from(wall.is_some()),
                        span.map(|(start, _)| start),
                        span.map(|(_, end)| end),
                        span_wall,
                        reminder.summary,
                        local.event.location(identity),
                        i64::from(local.event.occurrence_cancelled(identity)),
                    ],
                )?;
            }
        }
        tx.execute(
            "UPDATE resources
                SET reminder_known = 1, reminder_has_alarms = ?3, reminder_pending = ?4
              WHERE calendar_id = ?1 AND href = ?2",
            params![local.calendar.0, local.href, i64::from(has_alarms), pending,],
        )?;
        Ok(())
    }

    /// Where a Calendar's sync stands; empty when it never synced.
    pub fn sync_state(&self, calendar: CalendarId) -> Result<SyncState, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT sync_token, ctag, last_reconcile FROM calendar_sync
                 WHERE calendar_id = ?1",
                [calendar.0],
                |row| {
                    let last_reconcile: Option<i64> = row.get(2)?;
                    Ok(SyncState {
                        sync_token: row.get(0)?,
                        ctag: row.get(1)?,
                        last_reconcile: last_reconcile
                            .map(Timestamp::from_second)
                            .transpose()
                            .map_err(|err| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    2,
                                    rusqlite::types::Type::Integer,
                                    Box::new(err),
                                )
                            })?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Remembers where a Calendar's sync stands.
    pub fn set_sync_state(
        &self,
        calendar: CalendarId,
        state: &SyncState,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO calendar_sync (calendar_id, sync_token, ctag, last_reconcile)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (calendar_id) DO UPDATE
             SET sync_token = excluded.sync_token, ctag = excluded.ctag,
                 last_reconcile = excluded.last_reconcile",
            params![
                calendar.0,
                state.sync_token,
                state.ctag,
                state.last_reconcile.map(|ts| ts.as_second())
            ],
        )?;
        self.first_copies
            .borrow_mut()
            .retain(|(stored, _)| *stored != calendar);
        Ok(())
    }

    /// Saves where a Calendar's sync stands, but only when it still stands
    /// where `expected` says: the comparison and the write share one lock,
    /// so a run that waited on the server cannot overwrite a checkpoint
    /// another run saved meanwhile. Whether the save happened.
    pub fn set_sync_state_if(
        &self,
        calendar: CalendarId,
        expected: &SyncState,
        state: &SyncState,
    ) -> Result<bool, StoreError> {
        if &self.sync_state(calendar)? != expected {
            return Ok(false);
        }
        self.set_sync_state(calendar, state)?;
        Ok(true)
    }

    /// Stores the server's copy of a resource, as fetched: its exact bytes
    /// and its ETag, which Nextcloud sometimes omits.
    pub fn record_server_copy(
        &self,
        calendar: CalendarId,
        href: &str,
        etag: Option<&str>,
        raw: &[u8],
    ) -> Result<(), StoreError> {
        let copy = self.read_fetched(calendar, href, raw)?;
        copy.upsert(&self.conn, calendar, href, etag, raw)?;
        self.arrived.borrow_mut().extend(copy.arrived);
        Ok(())
    }

    /// Reads a fetched copy against the stored one: whether it is an
    /// Invitation whose time, place or repeat its organizer changed. A copy
    /// new to the store changes nothing but as [`Self::read_first`] says, and neither does one the user can't be
    /// told to be only an attendee of.
    fn read_fetched(
        &self,
        calendar: CalendarId,
        href: &str,
        raw: &[u8],
    ) -> Result<FetchedCopy, StoreError> {
        let event = EventResource::parse(raw)?;
        let uid = event.uid().to_owned();
        let unchanged = |last_seen| FetchedCopy {
            uid: uid.clone(),
            last_seen,
            arrived: None,
        };
        let stored: Option<(Vec<u8>, Option<Vec<u8>>)> = self
            .conn
            .query_row(
                "SELECT raw, last_seen_raw FROM resources
                  WHERE calendar_id = ?1 AND href = ?2 AND uid = ?3",
                params![calendar.0, href, uid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((before_raw, last_seen)) = stored else {
            return self.read_first(calendar, event);
        };
        if before_raw == raw {
            return Ok(unchanged(last_seen));
        }
        let me = self.user_addresses(calendar)?;
        if me.is_empty() || !event.is_invitation(&me) {
            return Ok(unchanged(None));
        }
        // A stored copy a newer parser rejects has nothing to compare.
        let Ok(before) = EventResource::parse(&before_raw) else {
            return Ok(unchanged(None));
        };
        // The Display zone is the reader's, who tells what really moved.
        let moved = |since: &EventResource| event.may_have_moved_since(since);
        let last_seen = last_seen.unwrap_or(before_raw);
        let waits = EventResource::parse(&last_seen).is_ok_and(|seen| moved(&seen));
        let arrived = moved(&before);
        Ok(FetchedCopy {
            uid,
            last_seen: waits.then_some(last_seen),
            arrived: arrived.then_some(ArrivedChange {
                calendar,
                before,
                now: event,
            }),
        })
    }

    /// Reads the first copy of an Event: new to the user, unless it is a
    /// Series its organizer cut off from an Invitation stored by an earlier
    /// sync (issue #579). That one's copy is then what the user last saw.
    fn read_first(
        &self,
        calendar: CalendarId,
        event: EventResource,
    ) -> Result<FetchedCopy, StoreError> {
        let uid = event.uid().to_owned();
        let key = (calendar, uid.clone());
        let cut_from = self.cut_from(calendar, &event)?;
        self.first_copies.borrow_mut().insert(key);
        let mut copy = FetchedCopy {
            uid,
            last_seen: None,
            arrived: None,
        };
        let Some((before, last_seen)) = cut_from else {
            return Ok(copy);
        };
        if EventResource::parse(&last_seen).is_ok_and(|seen| event.may_have_moved_since(&seen)) {
            copy.last_seen = Some(last_seen);
        }
        copy.arrived = event
            .may_have_moved_since(&before)
            .then_some(ArrivedChange {
                calendar,
                before,
                now: event,
            });
        Ok(copy)
    }

    /// The Series `event` was cut off from, and the copy of it the user last
    /// saw. Of several it is linked to, the latest: one split again keeps
    /// its older links.
    fn cut_from(
        &self,
        calendar: CalendarId,
        event: &EventResource,
    ) -> Result<Option<(EventResource, Vec<u8>)>, StoreError> {
        let siblings = event.siblings();
        let Some((start, _)) = event.times() else {
            return Ok(None);
        };
        if siblings.is_empty() || self.sync_state(calendar)? == SyncState::default() {
            return Ok(None);
        }
        // Stored under another href already: renamed, not new.
        let known: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM resources WHERE calendar_id = ?1 AND uid = ?2)",
            params![calendar.0, event.uid()],
            |row| row.get(0),
        )?;
        let me = self.user_addresses(calendar)?;
        if known || me.is_empty() || !event.is_invitation(&me) {
            return Ok(None);
        }
        let mut found: Option<(i64, EventResource, Vec<u8>)> = None;
        for uid in siblings {
            if self
                .first_copies
                .borrow()
                .contains(&(calendar, uid.clone()))
            {
                continue;
            }
            let stored: Option<(Vec<u8>, Option<Vec<u8>>)> = self
                .conn
                .query_row(
                    "SELECT raw, last_seen_raw FROM resources
                      WHERE calendar_id = ?1 AND uid = ?2 AND deleted_at IS NULL",
                    params![calendar.0, uid],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((raw, last_seen)) = stored else {
                continue;
            };
            let Ok(old) = EventResource::parse(&raw) else {
                continue;
            };
            let Some((old_start, _)) = old.times() else {
                continue;
            };
            // The link goes both ways: only the later one was cut off, and
            // nobody but its organizer cuts a Series.
            if old_start < start
                && old.is_series()
                && old.is_invitation(&me)
                && old.same_organizer(event)
                && found
                    .as_ref()
                    .is_none_or(|(latest, ..)| old_start > *latest)
            {
                found = Some((old_start, old, last_seen.unwrap_or(raw)));
            }
        }
        Ok(found.map(|(_, old, last_seen)| (old, last_seen)))
    }

    /// The addresses the user is known by in `calendar`'s Account; empty
    /// when none is known.
    pub(crate) fn user_addresses(&self, calendar: CalendarId) -> Result<Vec<String>, StoreError> {
        let account = self.calendar(calendar)?.and_then(|one| one.account);
        Ok(self
            .accounts()?
            .iter()
            .find(|one| Some(one.id) == account)
            .map(account_addresses)
            .unwrap_or_default())
    }

    /// The changes to Invitations stored since the last call.
    pub(crate) fn take_arrived_changes(&self) -> Vec<ArrivedChange> {
        self.arrived.take()
    }

    /// The user has seen what changed on this Invitation.
    pub(crate) fn forget_last_seen(
        &self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE resources SET last_seen_raw = NULL WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
        Ok(())
    }

    /// Stores a server copy, preserving a queued Delete's tombstone in
    /// the same transaction: the upsert and the tombstone land together,
    /// so no reader can catch the Event resurrected between them, and a
    /// crash leaves the delete queued on a hidden Event, not a visible
    /// one with its delete intent already gone.
    pub fn record_server_copy_keeping_delete(
        &mut self,
        calendar: CalendarId,
        href: &str,
        etag: Option<&str>,
        raw: &[u8],
        verified_etag: Option<&str>,
    ) -> Result<(), StoreError> {
        let copy = self.read_fetched(calendar, href, raw)?;
        let tx = self.conn.transaction()?;
        copy.upsert(&tx, calendar, href, etag, raw)?;
        let delete_pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending_changes
              WHERE calendar_id = ?1 AND href = ?2 AND kind IN ('delete', 'move')
                AND state = 'pending')",
            params![calendar.0, href],
            |row| row.get(0),
        )?;
        if delete_pending {
            tx.execute(
                "UPDATE resources SET deleted_at = ?3
                  WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href, Timestamp::now().as_second()],
            )?;
        }
        // The verified Create validator lands in the same transaction
        // as the copy it came from: a crash between the two could never
        // leave a waiting Delete without its baseline (which would
        // force a spurious conflict on restart).
        if let Some(verified) = verified_etag {
            tx.execute(
                "UPDATE pending_changes
                  SET intent = json_set(intent, '$.etag', ?3, '$.await_create', json('false'))
                  WHERE calendar_id = ?1 AND href = ?2 AND kind = 'delete'
                    AND state = 'pending'
                    AND json_extract(intent, '$.await_create') = 1",
                params![calendar.0, href, verified],
            )?;
        }
        tx.commit()?;
        self.arrived.borrow_mut().extend(copy.arrived);
        Ok(())
    }

    /// Records a server deletion — unless the row has become locally
    /// composed since the fetch that observed the deletion: a Create
    /// queued at this href during the GET owns the row, and tombstoning
    /// it would hide an unsent Event. Check and write share one lock.
    /// Whether the deletion was recorded.
    pub fn record_server_deletion_if_server(
        &mut self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<bool, StoreError> {
        let local: bool = self
            .conn
            .query_row(
                "SELECT origin = 'local' FROM resources
              WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false);
        if local {
            return Ok(false);
        }
        self.record_server_deletion(calendar, href)?;
        Ok(true)
    }

    /// Every live server resource's href and ETag in one Calendar, for
    /// the sync's ETag reconcile. Tombstoned resources stay out: the
    /// Pending changes that keep them own their fate until they reach
    /// the server. Locally composed rows stay out too: a 404 for a
    /// resource the server has never seen is expected, not a deletion.
    pub fn resource_etags(
        &self,
        calendar: CalendarId,
    ) -> Result<Vec<(String, Option<String>)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT href, etag FROM resources
             WHERE calendar_id = ?1 AND deleted_at IS NULL AND origin = 'server'
             ORDER BY href",
        )?;
        let rows = stmt.query_map([calendar.0], |row| {
            let href: String = row.get(0)?;
            let etag: Option<String> = row.get(1)?;
            Ok((href, etag))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The server's copy of a resource, tombstoned or not.
    pub fn server_copy(
        &self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<Option<ServerCopy>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT etag, raw, deleted_at IS NOT NULL, origin = 'local', version
                 FROM resources WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
                |row| {
                    Ok(ServerCopy {
                        etag: row.get(0)?,
                        raw: row.get(1)?,
                        deleted: row.get(2)?,
                        local: row.get(3)?,
                        version: row.get::<_, i64>(4)?.max(0) as u32,
                    })
                },
            )
            .optional()?)
    }

    /// Stores a locally composed resource: an Event the user created, or a
    /// Split's new Series. Its bytes are the local view until its PUT
    /// lands and brings back a server copy with an ETag.
    pub fn record_local_copy(
        &self,
        calendar: CalendarId,
        href: &str,
        raw: &[u8],
    ) -> Result<(), StoreError> {
        let uid = EventResource::parse(raw)?.uid().to_owned();
        // A row the server has confirmed is canonical (ADR 0006): a local
        // compose may only rewrite a row that is still purely local —
        // a Split tail being recomposed onto fresher bytes — never a
        // server-origin row, ETag or no ETag.
        match self.origin_of(calendar, href)? {
            Some(true) => {
                return Err(StoreError::NotALocalRow(format!(
                    "{href} has a server copy; a local compose cannot overwrite it"
                )));
            }
            Some(false) => {
                self.conn.execute(
                    "UPDATE resources SET uid = ?3, raw = ?4, deleted_at = NULL,
                         version = version + 1
                      WHERE calendar_id = ?1 AND href = ?2",
                    params![calendar.0, href, uid, raw],
                )?;
            }
            None => {
                self.conn.execute(
                    "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin)
                     VALUES (?1, ?2, ?3, NULL, ?4, 'local')",
                    params![calendar.0, href, uid, raw],
                )?;
            }
        }
        Ok(())
    }

    /// Whether a row is locally composed (`Some(false)`), server-origin
    /// (`Some(true)`), or absent (`None`).
    fn origin_of(&self, calendar: CalendarId, href: &str) -> Result<Option<bool>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT origin = 'server' FROM resources
                  WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
                |row| row.get::<_, bool>(0),
            )
            .optional()?)
    }

    /// Composes a local row and queues its change in one transaction: a
    /// crash must never leave a visible local Event with no intent to
    /// push it, nor an intent whose row never landed.
    pub fn queue_local_row(
        &mut self,
        calendar: CalendarId,
        href: &str,
        raw: &[u8],
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
    ) -> Result<ChangeId, StoreError> {
        let uid = EventResource::parse(raw)?.uid().to_owned();
        let tx = self.conn.transaction()?;
        insert_local_row_tx(&tx, calendar, href, &uid, raw)?;
        let id = insert_change_tx(&tx, target, kind, intent)?;
        tx.commit()?;
        Ok(id)
    }

    /// Queues a cross-Calendar Move in one transaction: the moved bytes
    /// become a local row in the target Calendar, the source row is
    /// tombstoned, and the Move intent (targeted at the source) is the
    /// one change that pushes both writes. When `cancel` is given (the
    /// source was an unclaimed local Create), cancelling it — deleting
    /// its row and preserving its Split descendants in the source
    /// Calendar — is part of the same transaction, so a crash can
    /// neither strand the Event rowless nor hide it with no intent.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_move_local(
        &mut self,
        calendar: CalendarId,
        href: &str,
        raw: &[u8],
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
        cancel: Option<Cancellation<'_>>,
        source_raw: &[u8],
    ) -> Result<ChangeId, StoreError> {
        let uid = EventResource::parse(raw)?.uid().to_owned();
        let tx = self.conn.transaction()?;
        if let Some((delete_rows, creates)) = cancel {
            apply_cancellation_tx(&tx, target.calendar, delete_rows, creates, None)?;
        }
        insert_local_row_tx(&tx, calendar, href, &uid, raw)?;
        if cancel.is_some() {
            // The cancellation deleted the source row whole; put its
            // tombstone back holding the *pre-move* bytes, so the Move
            // change (targeted at the source) has its anchor and a
            // discard restores the Event as it was before the move —
            // edits made with the move go with it when it is discarded.
            insert_local_row_tx(&tx, target.calendar, &target.href, &uid, source_raw)?;
        }
        let tombstoned = tx.execute(
            "UPDATE resources SET deleted_at = ?3
             WHERE calendar_id = ?1 AND href = ?2",
            params![target.calendar.0, target.href, Timestamp::now().as_second()],
        )?;
        if tombstoned != 1 {
            return Err(StoreError::NotALocalRow(format!(
                "no row to move at {}",
                target.href
            )));
        }
        let id = insert_change_tx(&tx, target, kind, intent)?;
        tx.commit()?;
        Ok(id)
    }

    /// Discards a pending Move in one transaction: the source stands
    /// again (untombstoned, or restored as the local Create it was
    /// cancelled from when the move was queued), the target row and
    /// the Move intent go with it (Split descendants preserved as
    /// Creates in the target Calendar, as for a discarded Create) —
    /// a crash must never split the restore from the cancellation and
    /// leave the still-queued Move to complete itself.
    #[allow(clippy::too_many_arguments)]
    pub fn discard_move(
        &mut self,
        source: &Target,
        target_calendar: CalendarId,
        target_href: &str,
        target_delete_rows: &[String],
        target_creates: &[(String, i64, serde_json::Value)],
        restore_raw: Option<&[u8]>,
        move_change: ChangeId,
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        match restore_raw {
            Some(raw) => {
                let uid = EventResource::parse(raw)?.uid().to_owned();
                insert_local_row_tx(&tx, source.calendar, &source.href, &uid, raw)?;
                insert_change_tx(
                    &tx,
                    source,
                    "create",
                    &serde_json::json!({"v": 1, "uid": uid, "claimed": false}),
                )?;
            }
            None => {
                tx.execute(
                    "UPDATE resources SET deleted_at = NULL
                     WHERE calendar_id = ?1 AND href = ?2",
                    params![source.calendar.0, source.href],
                )?;
            }
        }
        // A destination the server already owns is never hard-deleted
        // by a discard: the Move is resolved (its intent removed, the
        // source restored above) while the server copy stands.
        let target_is_server: Option<bool> = tx
            .query_row(
                "SELECT origin = 'server' FROM resources
                 WHERE calendar_id = ?1 AND href = ?2",
                params![target_calendar.0, target_href],
                |row| row.get::<_, bool>(0),
            )
            .optional()?;
        if target_is_server == Some(true) {
            tx.execute(
                "DELETE FROM pending_changes WHERE seq = ?1",
                [move_change.0],
            )?;
        } else {
            apply_cancellation_tx(
                &tx,
                target_calendar,
                target_delete_rows,
                target_creates,
                Some(move_change),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Queues a delete and tombstones its row in one transaction: a crash
    /// must never leave a runnable delete intent with the Event still
    /// showing, nor a hidden Event with nothing to delete it server-side.
    /// The intent is inserted first so the tombstone's sweep sees the
    /// reference that keeps the row.
    pub fn queue_delete_local(
        &mut self,
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
    ) -> Result<ChangeId, StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO pending_changes (calendar_id, href, recurrence_id, kind, intent)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                target.calendar.0,
                target.href,
                target.recurrence_id,
                kind,
                intent.to_string()
            ],
        )?;
        let id = ChangeId(tx.last_insert_rowid());
        tx.execute(
            "UPDATE resources SET deleted_at = ?3 WHERE calendar_id = ?1 AND href = ?2",
            params![target.calendar.0, target.href, Timestamp::now().as_second()],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(id)
    }

    /// Marks a resource deleted locally — the user's own delete — keeping
    /// a tombstone while anything local still refers to it.
    pub fn tombstone(&mut self, calendar: CalendarId, href: &str) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE resources SET deleted_at = ?3 WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href, Timestamp::now().as_second()],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Brings a tombstoned row back to life: the user undid their delete,
    /// or kept the server's copy in a delete race. The stored copy stands
    /// again exactly as the server last gave it.
    pub fn untombstone(&self, calendar: CalendarId, href: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE resources SET deleted_at = NULL WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
        Ok(())
    }

    /// Removes a locally composed row whole: the Event never reached the
    /// server, so nothing has to be cancelled there. Its Pending changes go
    /// with it. A row the server has confirmed is refused: its copy is
    /// the server's to delete, through a queued delete.
    pub fn remove_resource(&mut self, calendar: CalendarId, href: &str) -> Result<(), StoreError> {
        match self.origin_of(calendar, href)? {
            Some(false) => {}
            _ => {
                return Err(StoreError::NotALocalRow(format!(
                    "{href} has a server copy; only a locally composed row can be removed"
                )));
            }
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM resources WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Cancels an unclaimed local Create whole: queues a Create intent
    /// for each surviving Split tail (`(href, payload)` pairs), then
    /// removes the head row — cascading its Create/Split intents — all
    /// in one transaction, so a failure or crash mid-way rolls back to
    /// the pre-cancel state instead of stranding a tail or duplicating
    /// its intent on retry.
    pub fn apply_cancellation(
        &mut self,
        calendar: CalendarId,
        delete_rows: &[String],
        creates: &[(String, i64, serde_json::Value)],
        also_delete_change: Option<ChangeId>,
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        apply_cancellation_tx(&tx, calendar, delete_rows, creates, also_delete_change)?;
        tx.commit()?;
        Ok(())
    }

    /// Settles a replay's 404 observation atomically: only when the
    /// row still carries the ETag, bytes, and version the fetch
    /// started from
    /// (nobody else stored a newer copy meanwhile) and the change
    /// still stands at the expected revision. Tombstones the row,
    /// applies the optional intent rewrite/removal, all in one
    /// transaction — a delayed 404 can neither clear a concurrent
    /// settlement nor hide a newer head. Returns whether it settled.
    ///
    /// The bytes are compared as well as the ETag: a server that
    /// supplies no ETag would otherwise make `None == None` pass for
    /// a copy a concurrent pull replaced with different bytes, and
    /// the stale 404 would hide the replacement. Identical bytes are
    /// the unchanged copy whatever the validator situation.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_gone(
        &mut self,
        change: ChangeId,
        expected_revision: u32,
        calendar: CalendarId,
        href: &str,
        before_etag: Option<&str>,
        before_raw: Option<&[u8]>,
        before_version: Option<u32>,
        new_intent: Option<&serde_json::Value>,
        remove_intent: bool,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let row: Option<(Option<String>, bool, Vec<u8>, i64)> = tx
            .query_row(
                "SELECT etag, origin = 'local', raw, version FROM resources
                  WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, bool>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((etag, local, raw, version)) = row else {
            return Ok(false);
        };
        // The generation is compared too: bytes and ETag can both
        // coincide with the snapshot (a resource recreated identically
        // with no ETag, stored again by a concurrent pull), and only
        // the version knows the row was rewritten meanwhile.
        let version = version.max(0) as u32;
        if local
            || etag.as_deref() != before_etag
            || before_raw != Some(raw.as_slice())
            || before_version != Some(version)
        {
            return Ok(false);
        }
        let current_revision: Option<i64> = tx
            .query_row(
                "SELECT revision FROM pending_changes WHERE seq = ?1",
                [change.0],
                |row| row.get(0),
            )
            .optional()?;
        if current_revision != Some(i64::from(expected_revision)) {
            return Ok(false);
        }
        if let Some(intent) = new_intent {
            tx.execute(
                "UPDATE pending_changes SET intent = ?2, revision = revision + 1
                  WHERE seq = ?1",
                params![change.0, intent.to_string()],
            )?;
        }
        if remove_intent {
            tx.execute("DELETE FROM pending_changes WHERE seq = ?1", [change.0])?;
        }
        tx.execute(
            "UPDATE resources SET deleted_at = ?3
              WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href, Timestamp::now().as_second()],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(true)
    }

    /// Forgets a resource the server no longer has, keeping a tombstone
    /// while anything local still refers to it.
    pub fn record_server_deletion(
        &mut self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<(), StoreError> {
        self.tombstone(calendar, href)
    }

    /// Every Occurrence overlapping `window`, expanded on demand, in time
    /// order. Floating times happen at their clock time in `display`.
    ///
    /// The view is computed (ADR 0006): each Event's Pending changes are
    /// replayed over its stored copy in memory, in the order they were
    /// made, so the user's own Event shows their change while it travels.
    /// A reverted change stands as the server copy again; an intent that
    /// cannot apply is skipped, and what is underneath shows.
    pub fn occurrences(
        &self,
        window: Range<Timestamp>,
        display: &TimeZone,
    ) -> Result<Vec<StoredOccurrence>, StoreError> {
        let mut found = Vec::new();
        for local in self.local_events_in(window.clone())? {
            found.extend(
                local
                    .event
                    .occurrences(window.clone(), display)
                    .into_iter()
                    .map(|occurrence| StoredOccurrence {
                        calendar: local.calendar,
                        href: local.href.clone(),
                        occurrence,
                        pending: local.pending,
                        conflict: local.conflict,
                    }),
            );
        }
        found.sort_by_key(|stored| start(&stored.occurrence, display));
        Ok(found)
    }

    /// Every live Event's local view: its stored copy with its Pending
    /// changes replayed over it in the order they were made. A reverted
    /// change stands as the server copy again; an intent that cannot
    /// apply is skipped, and what is underneath shows.
    pub fn local_events(&self) -> Result<Vec<LocalEvent>, StoreError> {
        self.local_events_where("deleted_at IS NULL", [])
    }

    /// The local view of the live Event with `uid` in `calendar`, if any.
    pub fn local_event(
        &self,
        calendar: CalendarId,
        uid: &str,
    ) -> Result<Option<LocalEvent>, StoreError> {
        Ok(self
            .local_events_where(
                "deleted_at IS NULL AND calendar_id = ?1 AND uid = ?2",
                params![calendar.0, uid],
            )?
            .into_iter()
            .next())
    }

    /// How many live resources in `calendar` carry `uid`: more than one
    /// only mid-sync, or on a server breaking RFC 4791's UID rule.
    pub fn live_resources_with_uid(
        &self,
        calendar: CalendarId,
        uid: &str,
    ) -> Result<usize, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM resources
              WHERE deleted_at IS NULL AND calendar_id = ?1 AND uid = ?2",
            params![calendar.0, uid],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    fn local_events_where(
        &self,
        filter: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<LocalEvent>, StoreError> {
        self.local_events_matching(filter, params, None)
    }

    /// The live Events that may have an Occurrence in `window`, skipping the
    /// ones whose stored search span cannot reach it. A resource whose span
    /// is not known yet is read and indexed here, once. Pending changes can
    /// move an Event past its stored span, so while any exist every resource
    /// is read, as before.
    pub fn local_events_in(&self, window: Range<Timestamp>) -> Result<Vec<LocalEvent>, StoreError> {
        self.local_events_matching("deleted_at IS NULL", [], Some(&window))
    }

    fn local_events_matching(
        &self,
        filter: &str,
        params: impl rusqlite::Params,
        window: Option<&Range<Timestamp>>,
    ) -> Result<Vec<LocalEvent>, StoreError> {
        let changes = self.pending_changes()?;
        let replayed = replayed_by_resource(&changes);
        let mut found = Vec::new();
        let mut spans = Vec::new();
        let mut read = |rows: &mut rusqlite::Rows<'_>| -> Result<(), StoreError> {
            while let Some(row) = rows.next()? {
                let calendar = CalendarId(row.get(0)?);
                let href: String = row.get(1)?;
                let known: bool = row.get(3)?;
                let flags = replayed
                    .get(&(calendar, href.as_str()))
                    .cloned()
                    .unwrap_or_default();
                // Bytes were parsed when stored; if a newer parser rejects
                // them, the other Events must still show. The raw bytes stay.
                let Ok(mut event) = EventResource::parse(row.get_ref(2)?.as_blob()?) else {
                    continue;
                };
                let span = (!known).then(|| event.search_span());
                for change in flags.changes {
                    if let Some(intent) = Intent::from_stored(&change.kind, &change.intent) {
                        let _ = intent.replay_over(&mut event);
                    }
                }
                found.push(LocalEvent {
                    calendar,
                    href: href.clone(),
                    event,
                    pending: flags.pending,
                    conflict: flags.conflict,
                    last_seen: row
                        .get_ref(4)?
                        .as_blob_or_null()?
                        .and_then(|raw| EventResource::parse(raw).ok()),
                });
                if let Some(span) = span {
                    spans.push((calendar, href, span));
                }
            }
            Ok(())
        };
        match window {
            // Two reads, not one `OR`: each uses its own partial index
            // instead of scanning every raw blob. The window's seconds are
            // this process's own integers, never text from outside.
            Some(window) if changes.is_empty() => {
                let unindexed = "SELECT calendar_id, href, raw, span_known, last_seen_raw FROM resources \
                                  WHERE deleted_at IS NULL AND span_known = 0";
                read(&mut self.conn.prepare(unindexed)?.query([])?)?;
                let open = format!(
                    "SELECT calendar_id, href, raw, span_known, last_seen_raw FROM resources \
                      WHERE deleted_at IS NULL AND span_known = 1 AND span_last IS NULL \
                        AND span_first <= {}",
                    window.end.as_second()
                );
                read(&mut self.conn.prepare(&open)?.query([])?)?;
                let closed = format!(
                    "SELECT calendar_id, href, raw, span_known, last_seen_raw FROM resources \
                      WHERE deleted_at IS NULL AND span_known = 1 AND span_last IS NOT NULL \
                        AND span_last >= {} AND span_first <= {}",
                    window.start.as_second(),
                    window.end.as_second()
                );
                read(&mut self.conn.prepare(&closed)?.query([])?)?;
            }
            _ => {
                let sql = format!(
                    "SELECT calendar_id, href, raw, span_known, last_seen_raw FROM resources WHERE {filter}"
                );
                read(&mut self.conn.prepare(&sql)?.query(params)?)?;
            }
        }
        // The two indexed branches come back unordered.
        found.sort_by(|a, b| {
            a.calendar
                .0
                .cmp(&b.calendar.0)
                .then_with(|| a.href.cmp(&b.href))
        });
        if !spans.is_empty() {
            // One transaction: a store's first read indexes thousands of rows,
            // and each autocommit would be its own fsync.
            let tx = self.conn.unchecked_transaction()?;
            for (calendar, href, span) in spans {
                tx.execute(
                    "UPDATE resources SET span_known = 1, span_first = ?3, span_last = ?4
                      WHERE calendar_id = ?1 AND href = ?2 AND span_known = 0",
                    params![calendar.0, href, span.first, span.last],
                )?;
            }
            tx.commit()?;
        }
        Ok(found)
    }

    /// Queues a change behind every earlier one. Its target resource must
    /// be in the store.
    pub fn queue_change(
        &self,
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
    ) -> Result<ChangeId, StoreError> {
        self.conn.execute(
            "INSERT INTO pending_changes (calendar_id, href, recurrence_id, kind, intent)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                target.calendar.0,
                target.href,
                target.recurrence_id,
                kind,
                intent.to_string()
            ],
        )?;
        Ok(ChangeId(self.conn.last_insert_rowid()))
    }

    /// Queues a change that replaces the earlier *pending or conflicted*
    /// change of the same kind on the same target, keeping its place in
    /// the order. This is the offline Reply's amend; any other kind queues
    /// behind everything instead.
    pub fn queue_change_amending(
        &self,
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
    ) -> Result<ChangeId, StoreError> {
        let existing = self.conn.query_row(
            "SELECT seq FROM pending_changes
              WHERE calendar_id = ?1 AND href = ?2 AND recurrence_id = ?3
                AND kind = ?4 AND state IN ('pending', 'conflict')
              ORDER BY seq DESC LIMIT 1",
            params![target.calendar.0, target.href, target.recurrence_id, kind],
            |row| row.get::<_, i64>(0),
        );
        match existing {
            Ok(seq) => {
                self.conn.execute(
                    "UPDATE pending_changes
                      SET intent = ?5, state = 'pending', conflict_reason = NULL,
                          attempts = 0, next_attempt_at = NULL,
                          revision = revision + 1
                      WHERE seq = ?4",
                    params![
                        target.calendar.0,
                        target.href,
                        target.recurrence_id,
                        seq,
                        intent.to_string()
                    ],
                )?;
                Ok(ChangeId(seq))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => self.queue_change(target, kind, intent),
            Err(other) => Err(other.into()),
        }
    }

    /// Every Pending change, Conflicts and reverted ones included, oldest
    /// first.
    pub fn pending_changes(&self) -> Result<Vec<PendingChange>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, calendar_id, href, recurrence_id, kind, intent, state,
                    conflict_reason, attempts, next_attempt_at, revision, push_claimed_at_ms
             FROM pending_changes ORDER BY seq",
        )?;
        let mut rows = stmt.query([])?;
        let mut changes = Vec::new();
        while let Some(row) = rows.next()? {
            let state = match row.get_ref(6)?.as_str()? {
                "conflict" => ChangeState::Conflict(row.get(7)?),
                "reverted" => ChangeState::Reverted,
                _ => ChangeState::Pending,
            };
            let next_attempt_at: Option<i64> = row.get(9)?;
            let push_claimed_at_ms: Option<i64> = row.get(11)?;
            changes.push(PendingChange {
                id: ChangeId(row.get(0)?),
                target: Target {
                    calendar: CalendarId(row.get(1)?),
                    href: row.get(2)?,
                    recurrence_id: row.get(3)?,
                },
                kind: row.get(4)?,
                intent: serde_json::from_str(row.get_ref(5)?.as_str()?)?,
                state,
                attempts: u32::try_from(row.get::<_, i64>(8)?).unwrap_or(0),
                revision: u32::try_from(row.get::<_, i64>(10)?).unwrap_or(0),
                push_claimed_at: push_claimed_at_ms
                    .map(Timestamp::from_millisecond)
                    .transpose()
                    .map_err(|err| {
                        rusqlite::Error::FromSqlConversionFailure(
                            11,
                            rusqlite::types::Type::Integer,
                            Box::new(err),
                        )
                    })?,
                next_attempt_at: next_attempt_at
                    .map(Timestamp::from_second)
                    .transpose()
                    .map_err(|err| {
                        rusqlite::Error::FromSqlConversionFailure(
                            9,
                            rusqlite::types::Type::Integer,
                            Box::new(err),
                        )
                    })?,
            });
        }
        Ok(changes)
    }

    /// How many of the Account's changes are in each state, for status
    /// reporting: held changes on Disabled Calendars are excluded (they
    /// stay counted in the Account-removal warning's unsynced total).
    pub fn change_counts(&self, account: AccountId) -> Result<ChangeCounts, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT p.state, count(*) FROM pending_changes p
               JOIN calendars c ON c.id = p.calendar_id
              WHERE c.account_id = ?1 AND c.disabled = 0 GROUP BY p.state",
        )?;
        let rows = stmt.query_map([account.0], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut counts = ChangeCounts::default();
        for row in rows {
            let (state, how_many) = row?;
            let how_many = u32::try_from(how_many).unwrap_or(u32::MAX);
            match state.as_str() {
                "pending" => counts.pending = how_many,
                "conflict" => counts.conflict = how_many,
                "reverted" => counts.reverted = how_many,
                _ => {}
            }
        }
        Ok(counts)
    }

    /// Drops every reverted change of a Calendar: the user dismissed the
    /// notice that its read-only state reverted them. How many went.
    pub fn dismiss_reverted(&mut self, calendar: CalendarId) -> Result<u32, StoreError> {
        // The notice rows are often the last reference keeping a hidden
        // local row (a reverted Create, say): purge in the same
        // transaction, as remove_change does.
        let tx = self.conn.transaction()?;
        let gone = tx.execute(
            "DELETE FROM pending_changes WHERE calendar_id = ?1 AND state = 'reverted'",
            [calendar.0],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(u32::try_from(gone).unwrap_or(u32::MAX))
    }

    /// The lock a sync run holds on a Calendar while it pushes and pulls
    /// it. Take it with the store unlocked: the run waits on it, and the
    /// run holding it needs the store meanwhile.
    pub fn calendar_sync_lock(&self, calendar: CalendarId) -> Arc<Mutex<()>> {
        Arc::clone(self.calendar_sync.borrow_mut().entry(calendar).or_default())
    }

    /// Marks a change as being sent, if it is still a Pending change no
    /// other push is sending: one discarded since the push read
    /// it is not sent, and neither is one already on the wire.
    pub fn begin_push(&self, change: ChangeId) -> Result<PushClaim, StoreError> {
        let pending: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending_changes
              WHERE seq = ?1 AND state = 'pending')",
            params![change.0],
            |row| row.get(0),
        )?;
        if !pending {
            return Ok(PushClaim::Gone);
        }
        if self.in_flight.borrow().contains_key(&change) {
            return Ok(PushClaim::Busy);
        }
        // The claim is durable before any request goes out (issue
        // #94): cleared when the outcome is recorded, so a crash
        // mid-push leaves evidence the write may have landed. A
        // leftover claim refuses discard until a later push settles the
        // change — and a push that finds one already there inherits
        // it: it must not clear evidence of a write it never sent.
        let inherited: Option<i64> = self.conn.query_row(
            "SELECT push_claimed_at_ms FROM pending_changes WHERE seq = ?1",
            params![change.0],
            |row| row.get(0),
        )?;
        if inherited.is_some() {
            self.in_flight.borrow_mut().insert(change, None);
            return Ok(PushClaim::Claimed);
        }
        let token = now_ms();
        match self.conn.execute(
            "UPDATE pending_changes SET push_claimed_at_ms = ?2
              WHERE seq = ?1 AND state = 'pending'",
            params![change.0, token],
        ) {
            Ok(1) => {
                self.in_flight.borrow_mut().insert(change, Some(token));
                Ok(PushClaim::Claimed)
            }
            Ok(_) => Ok(PushClaim::Gone),
            Err(err) => Err(err.into()),
        }
    }

    /// Clears the mark once the push recorded the change's outcome —
    /// the durable claim too (issue #94), including settled pushes
    /// that recorded no outcome because nothing was sent. A claim
    /// this push inherited is kept: a pre-write failure now proves
    /// nothing about the earlier push that left it. A failed clear
    /// leaves a refusal a later settled push clears.
    pub fn end_push(&self, change: ChangeId) -> Result<(), StoreError> {
        let token = self.in_flight.borrow_mut().remove(&change);
        if let Some(Some(token)) = token {
            self.conn.execute(
                "UPDATE pending_changes
                  SET push_claimed_at_ms = NULL
                  WHERE seq = ?1 AND push_claimed_at_ms = ?2",
                params![change.0, token],
            )?;
        }
        Ok(())
    }

    /// Whether a push is sending the change right now.
    pub fn is_in_flight(&self, change: ChangeId) -> bool {
        self.in_flight.borrow().contains_key(&change)
    }

    /// Counts one more failed push of a change, and when the next one may
    /// try again. `None` means "as soon as possible" again.
    pub fn note_attempt(
        &self,
        change: ChangeId,
        next_attempt_at: Option<Timestamp>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes
              SET attempts = attempts + 1, next_attempt_at = ?2,
                  push_claimed_at_ms = NULL
              WHERE seq = ?1",
            params![change.0, next_attempt_at.map(|at| at.as_second())],
        )?;
        Ok(())
    }

    /// The attempt count stored for a change, if it still exists. A push
    /// recording an attempt unconditionally computes its backoff from
    /// this rather than the snapshot it claimed, which an amendment may
    /// have reset meanwhile (issue #226).
    pub fn attempts(&self, change: ChangeId) -> Result<Option<u32>, StoreError> {
        let attempts: Option<i64> = self
            .conn
            .query_row(
                "SELECT attempts FROM pending_changes WHERE seq = ?1",
                params![change.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(attempts.map(|count| u32::try_from(count).unwrap_or(0)))
    }

    /// Counts one more failed push whose write may have landed
    /// unconfirmed, even if the Pending intent was amended meanwhile.
    pub fn note_unconfirmed_attempt(
        &self,
        change: ChangeId,
        next_attempt_at: Option<Timestamp>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes
              SET attempts = attempts + 1, next_attempt_at = ?2,
                  push_claimed_at_ms = NULL
              WHERE seq = ?1",
            params![change.0, next_attempt_at.map(|next| next.as_second())],
        )?;
        Ok(())
    }

    /// Counts one more failed push — only when the change is still the
    /// revision that was sent: an amendment meanwhile owns the intent.
    /// Whether the attempt was noted.
    pub fn note_attempt_at_revision(
        &self,
        change: ChangeId,
        revision: u32,
        next_attempt_at: Option<Timestamp>,
    ) -> Result<bool, StoreError> {
        let gone = self.conn.execute(
            "UPDATE pending_changes
              SET attempts = attempts + 1, next_attempt_at = ?3,
                  push_claimed_at_ms = NULL
              WHERE seq = ?1 AND revision = ?2",
            params![
                change.0,
                i64::from(revision),
                next_attempt_at.map(|at| at.as_second())
            ],
        )?;
        Ok(gone == 1)
    }

    /// Marks a Conflict — only for the revision that was sent; an
    /// amended intent stays pending for its own push. Whether it marked.
    pub fn mark_conflict_at_revision(
        &self,
        change: ChangeId,
        revision: u32,
        reason: &str,
    ) -> Result<bool, StoreError> {
        let gone = self.conn.execute(
            "UPDATE pending_changes
              SET state = 'conflict', conflict_reason = ?3,
                  push_claimed_at_ms = NULL
              WHERE seq = ?1 AND revision = ?2",
            params![change.0, i64::from(revision), reason],
        )?;
        Ok(gone == 1)
    }

    /// Drops a change — only the revision that was sent. An amendment
    /// made while its push was in flight keeps its intent queued for the
    /// next push. Whether the row went.
    pub fn remove_change_at_revision(
        &mut self,
        change: ChangeId,
        revision: u32,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let gone = tx.execute(
            "DELETE FROM pending_changes WHERE seq = ?1 AND revision = ?2",
            params![change.0, i64::from(revision)],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(gone == 1)
    }

    /// Drops a pending Split and its still-local tail row in one
    /// transaction. A tail the server already confirms (the create
    /// landed, its bookkeeping did not) is left standing: only the
    /// intent goes.
    /// Puts a change back to pending, fresh: the user retried it, or a
    /// resolution amended it. Backoff and Conflict reason are forgotten;
    /// an outstanding durable claim is not — retry sent no request, so
    /// it proves nothing about a possibly landed earlier write.
    pub fn mark_pending(&self, change: ChangeId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes
              SET state = 'pending', conflict_reason = NULL,
                  attempts = 0, next_attempt_at = NULL
              WHERE seq = ?1",
            [change.0],
        )?;
        Ok(())
    }

    /// Rewrites a change's intent in place — a resolution amending it,
    /// like "delete anyway" marking the delete forced.
    pub fn set_intent(
        &self,
        change: ChangeId,
        intent: &serde_json::Value,
    ) -> Result<(), StoreError> {
        self.set_intent_checked(change, intent).map(|_| ())
    }

    /// Like `set_intent`, but reports whether a row was actually
    /// updated: a change discarded while its push was in flight has no
    /// row left to mark, and the push must stop instead of sending a
    /// write for an intent the user already dropped.
    pub fn set_intent_checked(
        &self,
        change: ChangeId,
        intent: &serde_json::Value,
    ) -> Result<bool, StoreError> {
        let updated = self.conn.execute(
            "UPDATE pending_changes SET intent = ?2 WHERE seq = ?1",
            params![change.0, intent.to_string()],
        )?;
        Ok(updated == 1)
    }

    /// Rewrites a change's intent only at the expected revision,
    /// bumping it: the compare and the write share one lock, so a
    /// concurrent push cannot clear or confirm over this push's
    /// attempt. Returns the new revision, or `None` when the row is
    /// gone or another transition landed first.
    pub fn set_intent_at_revision(
        &self,
        change: ChangeId,
        expected_revision: u32,
        intent: &serde_json::Value,
    ) -> Result<Option<u32>, StoreError> {
        let updated = self.conn.execute(
            "UPDATE pending_changes
              SET intent = ?2, revision = revision + 1
              WHERE seq = ?1 AND revision = ?3",
            params![change.0, intent.to_string(), i64::from(expected_revision)],
        )?;
        Ok((updated == 1).then(|| expected_revision + 1))
    }

    /// Rewrites a change's intent unconditionally, advancing its
    /// revision in the same operation, and returns the new revision:
    /// the forced path for a write this push itself just proved (a
    /// direct 2xx) whose CAS lost to a concurrent push's transition.
    /// The returned token invalidates every earlier attempt's outcome
    /// for this change, exactly as a won CAS would — reading the
    /// standing revision afterwards could adopt a token that belongs
    /// to the concurrent attempt instead. `None` when no row stands.
    pub fn set_intent_bumping_revision(
        &self,
        change: ChangeId,
        intent: &serde_json::Value,
    ) -> Result<Option<u32>, StoreError> {
        let updated = self.conn.execute(
            "UPDATE pending_changes SET intent = ?2, revision = revision + 1
              WHERE seq = ?1",
            params![change.0, intent.to_string()],
        )?;
        if updated != 1 {
            return Ok(None);
        }
        let revision: i64 = self.conn.query_row(
            "SELECT revision FROM pending_changes WHERE seq = ?1",
            [change.0],
            |row| row.get(0),
        )?;
        Ok(u32::try_from(revision).ok())
    }

    /// Marks a Split Attempted and saves its recomposed tail row in one
    /// transaction, only from the expected phase+revision: a discard
    /// or a concurrent push's transition since the snapshot aborts the
    /// whole thing (no tail written, no phase marked), and a landed
    /// mark makes the tail's existence and the phase agree atomically.
    /// Returns the new revision.
    #[allow(clippy::too_many_arguments)]
    pub fn save_split_tail_attempt(
        &mut self,
        change: ChangeId,
        expected_phase: &str,
        expected_revision: u32,
        intent: &serde_json::Value,
        calendar: CalendarId,
        tail_href: &str,
        tail_raw: &[u8],
    ) -> Result<Option<u32>, StoreError> {
        let tx = self.conn.transaction()?;
        let current: Option<(String, i64)> = tx
            .query_row(
                "SELECT intent, revision FROM pending_changes WHERE seq = ?1",
                [change.0],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        let Some((current_intent, revision)) = current else {
            return Ok(None);
        };
        if revision != i64::from(expected_revision) {
            return Ok(None);
        }
        let phase = serde_json::from_str::<serde_json::Value>(&current_intent)
            .ok()
            .map(
                |value| match value.get("phase").and_then(serde_json::Value::as_str) {
                    Some(phase) => phase.to_owned(),
                    None if value
                        .get("truncated")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false) =>
                    {
                        "attempted".to_owned()
                    }
                    None => "none".to_owned(),
                },
            )
            .unwrap_or_else(|| "none".to_owned());
        if phase != expected_phase {
            return Ok(None);
        }
        let uid = EventResource::parse(tail_raw)?.uid().to_owned();
        tx.execute(
            "UPDATE pending_changes SET intent = ?2, revision = revision + 1
              WHERE seq = ?1",
            params![change.0, intent.to_string()],
        )?;
        // A server-origin tail row (a concurrent push already created
        // it) is left standing; only a purely local tail is rewritten.
        let tail_origin: Option<bool> = tx
            .query_row(
                "SELECT origin = 'server' FROM resources
                  WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, tail_href],
                |row| row.get::<_, bool>(0),
            )
            .optional()?;
        if tail_origin != Some(true) {
            tx.execute(
                "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin)
                 VALUES (?1, ?2, ?3, NULL, ?4, 'local')
                 ON CONFLICT (calendar_id, href) DO UPDATE
                 SET uid = excluded.uid, raw = excluded.raw, deleted_at = NULL,
                     version = resources.version + 1",
                params![calendar.0, tail_href, uid, tail_raw],
            )?;
        }
        // A Delete already queued on this tail keeps it hidden: the
        // recompose must not resurrect it in the occurrence view.
        let tail_delete_pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending_changes
              WHERE calendar_id = ?1 AND href = ?2 AND kind IN ('delete', 'move')
                AND state = 'pending')",
            params![calendar.0, tail_href],
            |row| row.get(0),
        )?;
        if tail_delete_pending {
            tx.execute(
                "UPDATE resources SET deleted_at = ?3
                  WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, tail_href, Timestamp::now().as_second()],
            )?;
        }
        tx.commit()?;
        Ok(Some(expected_revision + 1))
    }

    pub fn mark_conflict(&self, change: ChangeId, reason: &str) -> Result<(), StoreError> {
        self.set_state(change, "conflict", Some(reason))
    }

    pub fn mark_reverted(&self, change: ChangeId) -> Result<(), StoreError> {
        self.set_state(change, "reverted", None)
    }

    /// Puts a change back to the reverted state, remembering why.
    pub fn mark_reverted_with_reason(
        &self,
        change: ChangeId,
        reason: &str,
    ) -> Result<(), StoreError> {
        self.set_state(change, "reverted", Some(reason))
    }

    /// Drops a change: it reached the server, or the user discarded it.
    /// Cancels a queued Delete whole: the tombstone lifts and the intent
    /// goes in one transaction. Splitting the two would let a crash
    /// between them leave the Delete queued over a live row — the
    /// next push would then delete the server Event the user kept.
    pub fn cancel_delete(
        &mut self,
        change: ChangeId,
        calendar: CalendarId,
        href: &str,
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE resources SET deleted_at = NULL WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
        tx.execute("DELETE FROM pending_changes WHERE seq = ?1", [change.0])?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn remove_change(&mut self, change: ChangeId) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM pending_changes WHERE seq = ?1", [change.0])?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(())
    }

    fn set_state(
        &self,
        change: ChangeId,
        state: &str,
        reason: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes SET state = ?2, conflict_reason = ?3 WHERE seq = ?1",
            params![change.0, state, reason],
        )?;
        Ok(())
    }
}

/// The Pending changes that shape each resource's local view, by row: its
/// pending and Conflict flags, and the intents to replay in the order they
/// were made. A Split flags the new Series' row too; a reverted change is
/// neither, for the server copy stands again.
fn replayed_by_resource<'a>(
    changes: &'a [PendingChange],
) -> HashMap<(CalendarId, &'a str), ReplayFlags<'a>> {
    let mut by: HashMap<(CalendarId, &'a str), ReplayFlags<'a>> = HashMap::new();
    for change in changes {
        let (pending, conflict) = match &change.state {
            ChangeState::Pending => (true, false),
            ChangeState::Conflict(_) => (false, true),
            ChangeState::Reverted => continue,
        };
        for key in affected_rows(change) {
            let entry = by.entry(key).or_default();
            entry.pending |= pending;
            entry.conflict |= conflict;
            // The Split replays its truncation over its own row; its tail
            // row's bytes are already its local view.
            if key.1 == change.target.href {
                entry.changes.push(change);
            }
        }
    }
    by
}

/// The rows one Pending change names: its target, a Split's new Series, and
/// a Move's destination. Only the target's bytes are replayed; the others
/// carry the change's status.
fn affected_rows(change: &PendingChange) -> impl Iterator<Item = (CalendarId, &str)> {
    let target = Some((change.target.calendar, change.target.href.as_str()));
    let tail = Intent::split_tail_href(&change.kind, &change.intent)
        .map(|href| (change.target.calendar, href));
    // A Move's destination card shows the Move's pending/conflict state even
    // though the intent is keyed to the source (whose row is hidden): status
    // only - the destination row's bytes are already its local view, so the
    // intent must not replay over them.
    let destination = match Intent::from_stored(&change.kind, &change.intent) {
        Some(Intent::Move { calendar_id, .. }) => change
            .intent
            .get("href")
            .and_then(serde_json::Value::as_str)
            .map(|href| (CalendarId::from_raw(calendar_id), href)),
        _ => None,
    };
    [target, tail, destination].into_iter().flatten()
}

/// A fingerprint of the Pending changes naming each row, by identity: the
/// Reminder projection is rebuilt when it changes (#328). Every write to
/// `pending_changes` - queue, amend, discard, revert, remove - changes it,
/// so no write path can miss its invalidation; a mismatch on read is the
/// safety net.
fn pending_stamps(changes: &[PendingChange]) -> HashMap<(i64, String), String> {
    use std::fmt::Write as _;

    let mut stamps: HashMap<(i64, String), String> = HashMap::new();
    for change in changes {
        let state = match &change.state {
            ChangeState::Pending => "pending",
            ChangeState::Conflict(_) => "conflict",
            ChangeState::Reverted => "reverted",
        };
        for (calendar, href) in affected_rows(change) {
            let stamp = stamps.entry((calendar.0, href.to_owned())).or_default();
            let intent = change.intent.to_string();
            // Lengths separate the parts, so no crafted intent can forge
            // another change's fingerprint.
            let _ = write!(
                stamp,
                "{}:{}:{}:{}:{}:{}:{};",
                change.id.0,
                change.revision,
                state,
                change.kind.len(),
                change.kind,
                intent.len(),
                intent
            );
        }
    }
    stamps
}

/// Whether a resource's projected firings need rebuilding: never built, or
/// built from other Pending changes.
fn reminder_stale(one: &Meta, stamp: Option<&str>) -> bool {
    !one.known || one.pending.as_deref() != stamp
}

/// An Occurrence's start and end as instants, All-day dates at midnight in
/// the Display zone.
fn placed_span(one: &crate::ical::Placed, display: &TimeZone) -> Option<(i64, i64)> {
    match one.occurrence.when {
        When::Timed { start, end } => Some((start.as_second(), end.as_second())),
        When::AllDay { start, end } => {
            let midnight = |date: jiff::civil::Date| {
                date.to_zoned_datetime(display.clone())
                    .ok()
                    .map(|zoned| zoned.timestamp().as_second())
            };
            Some((midnight(start)?, midnight(end)?))
        }
    }
}

/// One Occurrence's span and clock for the Reminder projection: the span
/// either as instants or as wall-clock components, and which they are.
#[derive(Clone)]
struct OccurrenceInfo {
    span: Option<(i64, i64)>,
    /// 0 an instant, 1 a Floating wall clock, 2 All-day dates.
    wall: i64,
}

/// The span and clock of one Occurrence, zone-independent for Floating and
/// All-day times so a Display-zone change rebuilds nothing (#328).
fn occurrence_info(one: &crate::ical::Placed, display: &TimeZone) -> Option<OccurrenceInfo> {
    match one.occurrence.when {
        When::AllDay { start, end } => Some(OccurrenceInfo {
            span: Some((crate::ical::wall_date(start)?, crate::ical::wall_date(end)?)),
            wall: 2,
        }),
        // Floating times belong to no zone: their wall clock is what the
        // Display zone places at query time.
        When::Timed { .. } if one.zone.is_none() => {
            let (start, end) = one.local?;
            Some(OccurrenceInfo {
                span: Some((
                    crate::ical::wall_seconds(start)?,
                    crate::ical::wall_seconds(end)?,
                )),
                wall: 1,
            })
        }
        When::Timed { .. } => Some(OccurrenceInfo {
            span: placed_span(one, display),
            wall: 0,
        }),
    }
}

/// A projected span in `display`: an instant stays, a wall clock resolves,
/// an All-day date starts its day.
fn resolve_span(display: &TimeZone, at: Option<i64>, wall: i64) -> Option<i64> {
    let at = at?;
    match wall {
        0 => Some(at),
        1 => crate::ical::resolve_wall(display, at),
        _ => {
            let date = TimeZone::UTC
                .to_datetime(Timestamp::from_second(at).ok()?)
                .date();
            date.to_zoned_datetime(display.clone())
                .ok()
                .map(|zoned| zoned.timestamp().as_second())
        }
    }
}

/// One resource's flags and intents for the read overlay.
#[derive(Clone, Default)]
struct ReplayFlags<'a> {
    pending: bool,
    conflict: bool,
    changes: Vec<&'a PendingChange>,
}

/// Hard-deletes every tombstone nothing refers to any more. Every table
/// that refers to resources must be checked here.
/// A cancelled Create's effects: the rows to delete and its preserved
/// Split descendants (href, queue seq, create payload) to keep.
pub type Cancellation<'a> = (&'a [String], &'a [(String, i64, serde_json::Value)]);
/// The owned form, while a queue is still computing it.
pub type OwnedCancellation = (Vec<String>, Vec<(String, i64, serde_json::Value)>);

/// Inserts (or refreshes) a locally composed row, refusing a href the
/// server already owns. Runs inside the caller's transaction.
fn insert_local_row_tx(
    tx: &Transaction<'_>,
    calendar: CalendarId,
    href: &str,
    uid: &str,
    raw: &[u8],
) -> Result<(), StoreError> {
    let server_origin: Option<bool> = tx
        .query_row(
            "SELECT origin = 'server' FROM resources
             WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
            |row| row.get::<_, bool>(0),
        )
        .optional()?;
    if server_origin == Some(true) {
        return Err(StoreError::NotALocalRow(format!(
            "{href} has a server copy; a local compose cannot overwrite it"
        )));
    }
    tx.execute(
        "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin)
         VALUES (?1, ?2, ?3, NULL, ?4, 'local')
         ON CONFLICT (calendar_id, href) DO UPDATE
         SET uid = excluded.uid, raw = excluded.raw, deleted_at = NULL,
             version = resources.version + 1",
        params![calendar.0, href, uid, raw],
    )?;
    Ok(())
}

/// Inserts one Pending change row inside the caller's transaction.
fn insert_change_tx(
    tx: &Transaction<'_>,
    target: &Target,
    kind: &str,
    intent: &serde_json::Value,
) -> Result<ChangeId, StoreError> {
    tx.execute(
        "INSERT INTO pending_changes (calendar_id, href, recurrence_id, kind, intent)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            target.calendar.0,
            target.href,
            target.recurrence_id,
            kind,
            intent.to_string()
        ],
    )?;
    Ok(ChangeId(tx.last_insert_rowid()))
}

fn apply_cancellation_tx(
    tx: &Transaction<'_>,
    calendar: CalendarId,
    delete_rows: &[String],
    creates: &[(String, i64, serde_json::Value)],
    also_delete_change: Option<ChangeId>,
) -> Result<(), StoreError> {
    let calendar_gone: bool = tx
        .query_row(
            "SELECT gone FROM calendars WHERE id = ?1",
            [calendar.0],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    for href in delete_rows {
        tx.execute(
            "DELETE FROM resources WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
    }
    if let Some(change) = also_delete_change {
        tx.execute("DELETE FROM pending_changes WHERE seq = ?1", [change.0])?;
    }
    for (href, seq, payload) in creates {
        tx.execute(
            "INSERT INTO pending_changes
                     (seq, calendar_id, href, recurrence_id, kind, intent, state, conflict_reason)
                 VALUES (?1, ?2, ?3, '', 'create', ?4, ?5, ?6)",
            params![
                seq,
                calendar.0,
                href,
                payload.to_string(),
                if calendar_gone { "conflict" } else { "pending" },
                calendar_gone.then_some("calendar-gone"),
            ],
        )?;
    }
    purge_unreferenced_tombstones(tx)?;
    Ok(())
}

fn purge_unreferenced_tombstones(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM resources AS r WHERE deleted_at IS NOT NULL AND NOT EXISTS (
             SELECT 1 FROM pending_changes AS p
             WHERE p.calendar_id = r.calendar_id AND p.href = r.href
         )",
        [],
    )?;
    Ok(())
}

fn start(occurrence: &Occurrence, display: &TimeZone) -> Timestamp {
    match occurrence.when {
        crate::ical::When::Timed { start, .. } => start,
        crate::ical::When::AllDay { start, .. } => start
            .to_zoned_datetime(display.clone())
            .map_or(Timestamp::MIN, |zoned| zoned.timestamp()),
    }
}

/// Creates the file readable by its owner only, before SQLite opens it:
/// SQLite gives its WAL and shared-memory files the same mode.
fn create_private(path: &Path) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    // An existing file keeps its mode on open; SQLite copies it to the WAL.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    drop(file);
    Ok(())
}

fn check_integrity(conn: &Connection) -> Result<(), OpenError> {
    let verdict: String = conn.pragma_query_value(None, "integrity_check", |row| row.get(0))?;
    if verdict == "ok" {
        Ok(())
    } else {
        Err(OpenError::Corrupt(verdict))
    }
}

/// How many pre-migration backups are kept beside the store.
const BACKUPS_KEPT: usize = 3;

/// Copies the store to `<name>.<UTC time>.v<version>.bak` beside it, then
/// deletes all but the newest few such copies. The names sort by time.
fn back_up(conn: &Connection, path: &Path, version: usize) -> Result<(), OpenError> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("the store's file name is not UTF-8"))?;
    let stamp = Timestamp::now().strftime("%Y%m%dT%H%M%S%NZ");
    let backup = path.with_file_name(format!("{name}.{stamp}.v{version}.bak"));
    let target = backup
        .to_str()
        .ok_or_else(|| io::Error::other("the backup path is not UTF-8"))?;
    create_private(&backup)?;
    if let Err(err) = conn.execute("VACUUM INTO ?1", [target]) {
        // An empty file left behind would count as the newest backup.
        let _ = fs::remove_file(&backup);
        return Err(err.into());
    }

    let dir = backup.parent().unwrap_or(Path::new("."));
    let mut old: Vec<_> = fs::read_dir(dir)?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|file| is_backup_of(name, file))
        .collect();
    old.sort();
    for file in &old[..old.len().saturating_sub(BACKUPS_KEPT)] {
        fs::remove_file(dir.join(file))?;
    }
    Ok(())
}

/// Migrations run with foreign keys off, as SQLite's table-rebuild recipe
/// needs (with them on, dropping the old table would cascade); this checks
/// that each migration left every reference intact before it commits.
fn check_foreign_keys(tx: &Transaction<'_>) -> Result<(), OpenError> {
    let broken: bool = tx.prepare("PRAGMA foreign_key_check")?.exists([])?;
    if broken {
        return Err(OpenError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
            Some("a migration broke a foreign key".into()),
        )));
    }
    Ok(())
}

/// Whether `file` is named like one of `back_up`'s copies of `name`:
/// `<name>.<YYYYMMDDTHHMMSS + 9 fraction digits>Z.v<version>.bak`.
fn is_backup_of(name: &str, file: &str) -> bool {
    let Some(rest) = file
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_suffix(".bak"))
    else {
        return false;
    };
    let Some((stamp, version)) = rest.split_once(".v") else {
        return false;
    };
    // Bytes, not str slices: a non-ASCII name must not split a character.
    let digits = |text: &[u8]| !text.is_empty() && text.iter().all(u8::is_ascii_digit);
    let stamp = stamp.as_bytes();
    stamp.len() == 25
        && digits(&stamp[..8])
        && stamp[8] == b'T'
        && digits(&stamp[9..24])
        && stamp[24] == b'Z'
        && digits(version.as_bytes())
}

/// Backfills `color = ''` Calendars (rows predating the colour column) from
/// the palette in list order, so they keep the colours they had when colour
/// was derived from position. A no-op on schemas without the column, which
/// the truncated migration sets in tests open.
fn backfill_calendar_colors(conn: &mut Connection) -> rusqlite::Result<()> {
    let has_color: bool = {
        let mut stmt = conn.prepare("PRAGMA table_info(calendars)")?;
        let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
        let mut found = false;
        for name in names {
            if name? == "color" {
                found = true;
            }
        }
        found
    };
    if !has_color {
        return Ok(());
    }
    // One transaction: an interrupted upgrade must not persist a partial
    // assignment, or the retry's blank enumeration would colour the
    // remaining Calendars differently than an uninterrupted run.
    let tx = conn.transaction()?;
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare("SELECT id, color FROM calendars ORDER BY id")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let mut used: Vec<&str> = rows
        .iter()
        .map(|(_, c)| c.as_str())
        .filter(|c| !c.is_empty())
        .collect();
    for (blank, (id, _)) in rows.iter().filter(|(_, c)| c.is_empty()).enumerate() {
        let assigned = CALENDAR_COLORS
            .iter()
            .find(|hex| !used.contains(hex))
            .copied()
            .unwrap_or(CALENDAR_COLORS[blank % CALENDAR_COLORS.len()]);
        tx.execute(
            "UPDATE calendars SET color = ?2 WHERE id = ?1",
            params![id, assigned],
        )?;
        used.push(assigned);
    }
    tx.commit()
}
/// One feed snapshot as rows to store: each `(href, uid, raw)`, whether
/// the snapshot was clean, and the validators it answered with.
pub struct FeedRows<'a> {
    pub resources: &'a [(String, String, Vec<u8>)],
    pub complete: bool,
    pub validators: &'a FeedValidators,
}

/// Inserts a Subscription's Calendar; `None` when the URL is taken.
fn insert_subscription(
    tx: &Transaction<'_>,
    url: &str,
    kind: SubscriptionKind,
    display_name: &str,
    display_name_override: Option<&str>,
) -> Result<Option<CalendarId>, StoreError> {
    let taken: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM calendars WHERE subscription_url = ?1)",
        [url],
        |row| row.get(0),
    )?;
    if taken {
        return Ok(None);
    }
    let color = first_unused_color(tx)?;
    let name = display_name_override.filter(|name| !name.is_empty());
    tx.execute(
        "INSERT INTO calendars (subscription_url, subscription_kind, href, display_name,
                                read_only, color, display_name_override)
         VALUES (?1, ?2, '', ?3, 1, ?4, ?5)",
        params![url, kind.as_str(), display_name, color, name],
    )?;
    Ok(Some(CalendarId(tx.last_insert_rowid())))
}

/// Stores a feed snapshot's rows and validators; see
/// [`Store::apply_feed_snapshot`]. Returns `(changed, removed)`.
fn write_feed_snapshot(
    tx: &Transaction<'_>,
    calendar: CalendarId,
    rows: &FeedRows<'_>,
) -> Result<(u32, u32), StoreError> {
    let mut changed = 0;
    for (href, uid, raw) in rows.resources {
        changed += tx.execute(
            "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin)
             VALUES (?1, ?2, ?3, NULL, ?4, 'server')
             ON CONFLICT (calendar_id, href) DO UPDATE
             SET uid = excluded.uid, raw = excluded.raw, deleted_at = NULL,
                 version = resources.version + 1
             WHERE resources.raw IS NOT excluded.raw OR resources.deleted_at IS NOT NULL",
            params![calendar.0, href, uid, raw],
        )? as u32;
    }
    let mut removed = 0;
    if rows.complete {
        let kept: HashSet<&str> = rows
            .resources
            .iter()
            .map(|(href, _, _)| href.as_str())
            .collect();
        let stored: Vec<String> = {
            let mut stmt = tx.prepare("SELECT href FROM resources WHERE calendar_id = ?1")?;
            let listed = stmt.query_map([calendar.0], |row| row.get(0))?;
            listed.collect::<Result<_, _>>()?
        };
        for href in stored.iter().filter(|href| !kept.contains(href.as_str())) {
            removed += tx.execute(
                "DELETE FROM resources WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
            )? as u32;
        }
    }
    tx.execute(
        "INSERT INTO calendar_sync (calendar_id, feed_etag, feed_last_modified)
         VALUES (?1, ?2, ?3)
         ON CONFLICT (calendar_id) DO UPDATE
         SET feed_etag = excluded.feed_etag,
             feed_last_modified = excluded.feed_last_modified",
        // Validators vouch for the whole body: after an unclean
        // snapshot they would answer 304 and freeze what was skipped.
        params![
            calendar.0,
            rows.validators.etag.as_deref().filter(|_| rows.complete),
            rows.validators
                .last_modified
                .as_deref()
                .filter(|_| rows.complete)
        ],
    )?;
    Ok((changed, removed))
}

/// See [`Store::set_subscription_name`].
fn write_subscription_name(
    conn: &Connection,
    calendar: CalendarId,
    name: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE calendars SET display_name = ?2
         WHERE id = ?1 AND subscription_url IS NOT NULL AND NOT disabled
           AND display_name <> ?2",
        params![calendar.0, name],
    )?;
    Ok(())
}

/// See [`Store::record_subscription_refresh`].
fn write_subscription_refresh(
    conn: &Connection,
    calendar: CalendarId,
    now: Timestamp,
    error: Option<&str>,
) -> Result<(), StoreError> {
    conn.execute(
        // A Subscription removed while it refreshed records nothing.
        "INSERT INTO calendar_sync (calendar_id, last_refresh, last_error)
         SELECT ?1, CASE WHEN ?3 IS NULL THEN ?2 END, ?3
          WHERE EXISTS (SELECT 1 FROM calendars WHERE id = ?1)
         ON CONFLICT (calendar_id) DO UPDATE
         SET last_refresh = CASE WHEN ?3 IS NULL THEN ?2 ELSE last_refresh END,
             last_error = ?3",
        params![calendar.0, now.as_second(), error],
    )?;
    Ok(())
}

/// The colour a newly inserted Calendar receives: the first palette colour
/// no Calendar uses yet, cycling by Calendar count once all are in use.
fn first_unused_color(conn: &Connection) -> Result<&'static str, StoreError> {
    let mut stmt = conn.prepare("SELECT color FROM calendars")?;
    let used = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(CALENDAR_COLORS
        .iter()
        .find(|color| !used.iter().any(|u| u == *color))
        .copied()
        .unwrap_or(CALENDAR_COLORS[used.len() % CALENDAR_COLORS.len()]))
}

/// The Calendar columns `calendar_from_row` reads, the default flag derived
/// from the singleton row included, so every listing answers the same.
const CALENDAR_COLUMNS: &str = "id, account_id, href, display_name, gone, read_only, color, hidden, disabled, display_name_override, default_reminder,
     id IN (SELECT calendar_id FROM default_calendar),
     subscription_url, subscription_kind,
     (SELECT last_refresh FROM calendar_sync WHERE calendar_id = calendars.id),
     (SELECT last_error FROM calendar_sync WHERE calendar_id = calendars.id),
     calendar_reminder_timed, calendar_reminder_all_day, source_reminders_silenced";

fn calendar_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredCalendar> {
    let subscription = match row.get::<_, Option<String>>(12)? {
        Some(url) => {
            let kind: String = row.get(13)?;
            let last_refresh: Option<i64> = row.get(14)?;
            Some(StoredSubscription {
                url,
                kind: SubscriptionKind::from_stored(&kind).ok_or_else(|| {
                    rusqlite::Error::FromSqlConversionFailure(
                        13,
                        rusqlite::types::Type::Text,
                        format!("unknown Subscription kind {kind:?}").into(),
                    )
                })?,
                last_refresh: last_refresh.and_then(|at| Timestamp::from_second(at).ok()),
                last_error: row.get(15)?,
            })
        }
        None => None,
    };
    Ok(StoredCalendar {
        id: CalendarId(row.get(0)?),
        account: row.get::<_, Option<i64>>(1)?.map(AccountId),
        subscription,
        href: row.get(2)?,
        display_name: row.get(3)?,
        gone: row.get(4)?,
        read_only: row.get(5)?,
        color: row.get(6)?,
        hidden: row.get(7)?,
        disabled: row.get(8)?,
        display_name_override: row.get(9)?,
        default_reminder: row.get(10)?,
        calendar_reminder: CalendarReminder {
            timed: row.get(16)?,
            all_day: row.get(17)?,
            silenced: row.get::<_, i64>(18)? != 0,
        },
        is_default: row.get(11)?,
    })
}

/// Runs each missing migration in its own transaction. Each takes the write
/// lock first and reads the version under it, so a concurrent open waits and
/// then finds the work done instead of running a migration twice.
fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<(), OpenError> {
    loop {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = user_version(&tx)?;
        let Some(sql) = migrations.get(version) else {
            return Ok(());
        };
        tx.execute_batch(sql)?;
        check_foreign_keys(&tx)?;
        set_user_version(&tx, version + 1)?;
        tx.commit()?;
    }
}

/// Reads a stored address list; an unreadable one counts as none.
fn addresses(text: String) -> Vec<String> {
    serde_json::from_str(&text).unwrap_or_default()
}

fn user_version(conn: &Connection) -> rusqlite::Result<usize> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok(usize::try_from(version).unwrap_or(usize::MAX))
}

fn set_user_version(tx: &Transaction<'_>, version: usize) -> rusqlite::Result<()> {
    tx.pragma_update(None, "user_version", version as i64)
}

/// Why the store could not be opened.
#[derive(Debug)]
pub enum OpenError {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    /// The file is not a readable SQLite database. It is left untouched.
    Corrupt(String),
    /// A newer tca wrote this store. It is left untouched.
    NewerSchema {
        found: usize,
        supported: usize,
    },
}

impl From<io::Error> for OpenError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<rusqlite::Error> for OpenError {
    fn from(err: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        match err.sqlite_error_code() {
            Some(NotADatabase | DatabaseCorrupt) => Self::Corrupt(err.to_string()),
            _ => Self::Sqlite(err),
        }
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "cannot open the local store: {err}"),
            Self::Sqlite(err) => write!(f, "cannot open the local store: {err}"),
            Self::Corrupt(why) => {
                write!(f, "the local store is damaged ({why}); it was left as is")
            }
            Self::NewerSchema { found, supported } => write!(
                f,
                "the local store was written by a newer tca (schema {found}, this one reads up to {supported}); it was left as is"
            ),
        }
    }
}

impl std::error::Error for OpenError {}

/// Why a store operation failed.
#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// A stored intent is not valid JSON.
    Intent(serde_json::Error),
    /// A resource's bytes are not an Event tca can read.
    Parse(ParseError),
    /// An operation asked for a locally composed row and found one the
    /// server has already confirmed.
    NotALocalRow(String),
}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

impl From<rusqlite::types::FromSqlError> for StoreError {
    fn from(err: rusqlite::types::FromSqlError) -> Self {
        Self::Sqlite(err.into())
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(err: serde_json::Error) -> Self {
        Self::Intent(err)
    }
}

impl From<ParseError> for StoreError {
    fn from(err: ParseError) -> Self {
        Self::Parse(err)
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(err) => write!(f, "local store: {err}"),
            Self::Parse(err) => write!(f, "local store: {err}"),
            Self::Intent(err) => write!(f, "local store: unreadable Pending change: {err}"),
            Self::NotALocalRow(why) => write!(f, "local store: {why}"),
        }
    }
}

impl std::error::Error for StoreError {}

fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// How far back and ahead the Reminder projection is materialised (#265):
/// the planner's startup catch-up spans a year, and ticks look ahead. The
/// retention keeps a day past that catch-up, so the exact-edge window it
/// asks for (computed a moment before the query) stays inside it instead of
/// falling back to expanding every Event.
const REMINDER_RETENTION: i64 = 367 * 86_400;
const REMINDER_HORIZON: i64 = 366 * 86_400;

/// How many resources one read rebuilds: enough to make progress on a bulk
/// import, few enough not to hold the store for the whole projection.
const REMINDER_BUILD_BUDGET: usize = 32;

/// How far a zone offset can move a wall clock from UTC, and then some:
/// Floating and All-day firings are searched this much wider before being
/// resolved in the Display zone. The same margin the iCalendar expansion
/// uses for its own clock walks.
const REMINDER_CLOCK_SLACK: i64 = 48 * 60 * 60;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_that_read_an_old_version_does_not_migrate_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let store = store_with_a_pending_change(&path, MIGRATIONS);
        // A second open that read user_version before the first committed.
        let mut late = Connection::open(&path).unwrap();
        migrate(&mut late, MIGRATIONS).unwrap();
        assert_eq!(store.pending_changes().unwrap().len(), 1);
    }

    #[test]
    fn upgrading_customer_colors_preserves_existing_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        {
            let mut store = Store::open_with(&path, &MIGRATIONS[..MIGRATIONS.len() - 1]).unwrap();
            store
                .replace_time_customer_colors(&[StoredTimeCustomerColor {
                    customer_id: 1,
                    customer: "Acme".into(),
                    clockodo_color: Some(3),
                    override_color: None,
                }])
                .unwrap();
            store.set_time_customer_color_override(1, Some(7)).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let customers = store.time_customer_colors().unwrap();
        assert_eq!(customers[0].clockodo_color, Some(3));
        assert_eq!(customers[0].override_color, Some(7));
        store
            .set_time_customer_color_override(1, Some(0x1123456))
            .unwrap();
        assert_eq!(
            store.time_customer_colors().unwrap()[0].override_color,
            Some(0x1123456)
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
                    &[2026],
                    Some(std::slice::from_ref(&absence)),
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
                    &[2026],
                    Some(std::slice::from_ref(&revised_absence)),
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
                    &[2026],
                    Some(std::slice::from_ref(&revised_absence)),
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
    fn upgrading_keeps_calendar_reminder_firings_with_the_new_settings_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        {
            let store = Store::open_with(&path, &MIGRATIONS[..MIGRATIONS.len() - 1]).unwrap();
            let account = add_account_at(&store, "me@example.org");
            store
                .conn
                .execute(
                    "INSERT INTO calendars (account_id, href, display_name)
                     VALUES (?1, '/cal/', 'Work')",
                    params![account.0],
                )
                .unwrap();
            let calendar = store.conn.last_insert_rowid();
            store
                .conn
                .execute(
                    "INSERT INTO resources (calendar_id, href, uid, raw)
                     VALUES (?1, '/cal/e.ics', 'event@tca', x'00')",
                    [calendar],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO reminder_firings
                     (calendar_id, href, uid, recurrence_id, trigger_at, title, cancelled)
                     VALUES (?1, '/cal/e.ics', 'event@tca', '', 0, 'Event', 0)",
                    [calendar],
                )
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let calendar = &store.all_calendars().unwrap()[0];
        assert_eq!(calendar.default_reminder, None);
        assert_eq!(calendar.calendar_reminder, CalendarReminder::default());
        let firings: i64 = store
            .conn
            .query_row("SELECT count(*) FROM reminder_firings", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(firings, 1);
    }

    #[test]
    fn upgrading_a_store_without_colours_backfills_them_in_list_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        {
            let before = MIGRATIONS.len() - 1;
            let store = Store::open_with(&path, &MIGRATIONS[..before]).unwrap();
            let account = add_account_at(&store, "me@example.org");
            for i in 0..8 {
                store
                    .conn
                    .execute(
                        "INSERT INTO calendars (account_id, href, display_name)
                     VALUES (?1, ?2, 'Calendar')",
                        params![account.0, format!("/{i}/")],
                    )
                    .unwrap();
            }
        }
        let store = Store::open_with(&path, MIGRATIONS).unwrap();
        let calendars = store.all_calendars().unwrap();
        let colors: Vec<&str> = calendars.iter().map(|c| c.color.as_str()).collect();
        assert_eq!(
            colors,
            [
                "#6e56cf", "#0b8fd6", "#12a37f", "#d98a0b", "#d9473f", "#d63f8c", "#5a7d8f",
                "#6e56cf",
            ]
        );
    }

    #[test]
    fn a_non_ascii_name_is_not_taken_for_a_backup() {
        assert!(is_backup_of(
            "tca.db",
            "tca.db.20261213T205533249869714Z.v1.bak"
        ));
        // 'é' is two bytes, spanning byte 8 where the 'T' belongs.
        assert!(!is_backup_of(
            "tca.db",
            "tca.db.1234567é205533249869714Z.v1.bak"
        ));
    }

    const V1: &str = "CREATE TABLE notes (body TEXT NOT NULL) STRICT;";

    fn backups(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut found: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "bak"))
            .collect();
        found.sort();
        found
    }

    const EVENT: &[u8] = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:20261201T000000Z\r\nDTSTART:20261214T090000Z\r\n\
DTEND:20261214T091500Z\r\nSUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    /// Whether the database names the Account's address column
    /// `email_address` (the current schema) rather than `label` (before the
    /// rename migration).
    fn has_email_address(store: &Store) -> bool {
        let mut stmt = store.conn.prepare("PRAGMA table_info(accounts)").unwrap();
        let names = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
        names
            .into_iter()
            .any(|name| name.unwrap() == "email_address")
    }

    /// Adds an Account the way the schema at `migrations` spells it: a
    /// truncated historical schema names the column `label`, the current one
    /// `email_address`.
    fn add_account_at(store: &Store, email_address: &str) -> AccountId {
        let column = if has_email_address(store) {
            "email_address"
        } else {
            "label"
        };
        store
            .conn
            .execute(
                &format!(
                    "INSERT INTO accounts (base_url, username, {column}) \
                     VALUES ('https://dav.example.org/', 'me', ?1)"
                ),
                params![email_address],
            )
            .unwrap();
        AccountId(store.conn.last_insert_rowid())
    }

    fn store_with_a_pending_change(path: &Path, migrations: &[&str]) -> Store {
        let store = Store::open_with(path, migrations).unwrap();
        let account = add_account_at(&store, "me@example.org");
        // Raw, so the fixture also seeds a store truncated to an old schema
        // version, whose `calendars` table lacks later columns (they take
        // their migration defaults, as a historical row's would).
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        store
            .conn
            .execute(
                "INSERT INTO resources (calendar_id, href, uid, raw)
                 VALUES (?1, '/cal/a.ics', ?2, ?3)",
                params![cal.0, EventResource::parse(EVENT).unwrap().uid(), EVENT],
            )
            .unwrap();
        let target = Target {
            calendar: cal,
            href: "/cal/a.ics".into(),
            recurrence_id: String::new(),
        };
        store
            .queue_change(&target, "retitle", &serde_json::json!({"v": 1}))
            .unwrap();
        store
    }

    #[test]
    fn rebuilding_a_table_in_a_migration_keeps_the_rows_that_refer_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        drop(store_with_a_pending_change(&path, &MIGRATIONS[..3]));
        // SQLite's documented way to change a table: build a new one, copy,
        // drop the old one, rename.
        let rebuild = "CREATE TABLE resources_new (
                calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
                href TEXT NOT NULL, uid TEXT NOT NULL, etag TEXT, raw BLOB NOT NULL,
                deleted_at INTEGER, origin TEXT NOT NULL, version INTEGER NOT NULL,
                span_known INTEGER NOT NULL DEFAULT 0, span_first INTEGER, span_last INTEGER,
                reminder_known INTEGER NOT NULL DEFAULT 0,
                reminder_has_alarms INTEGER NOT NULL DEFAULT 0,
                reminder_zone TEXT, reminder_from INTEGER, reminder_to INTEGER,
                reminder_pending TEXT, last_seen_raw BLOB,
                PRIMARY KEY (calendar_id, href)
            ) STRICT, WITHOUT ROWID;
            INSERT INTO resources_new SELECT * FROM resources;
            DROP TABLE resources;
            ALTER TABLE resources_new RENAME TO resources;";
        // Appended after every shipped migration, so it really runs.
        let upgraded: Vec<&str> = MIGRATIONS.iter().copied().chain([rebuild]).collect();
        let store = Store::open_with(&path, &upgraded).unwrap();
        assert_eq!(store.pending_changes().unwrap().len(), 1);
    }

    #[test]
    fn a_range_read_indexes_search_spans_once_and_skips_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_with(&dir.path().join("tca.db"), MIGRATIONS).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        let far = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:far@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20270214T090000Z\r\nDTEND:20270214T091500Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        store
            .record_server_copy(cal, "/cal/near.ics", None, EVENT)
            .unwrap();
        store
            .record_server_copy(cal, "/cal/far.ics", None, far)
            .unwrap();
        let window = "2026-12-14T00:00:00Z".parse::<Timestamp>().unwrap()
            .."2026-12-21T00:00:00Z".parse::<Timestamp>().unwrap();
        let hrefs = |events: Vec<LocalEvent>| -> Vec<String> {
            events.into_iter().map(|event| event.href).collect()
        };
        // Unknown spans are read once, both of them.
        assert_eq!(
            hrefs(store.local_events_in(window.clone()).unwrap()),
            ["/cal/far.ics", "/cal/near.ics"]
        );
        let known: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM resources WHERE span_known = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(known, 2);
        // Now the far one is skipped by its span.
        assert_eq!(
            hrefs(store.local_events_in(window.clone()).unwrap()),
            ["/cal/near.ics"]
        );
        // New bytes make the span stale, so the next read reindexes it.
        store
            .record_server_copy(cal, "/cal/near.ics", None, far)
            .unwrap();
        assert_eq!(
            store
                .conn
                .query_row(
                    "SELECT span_known FROM resources WHERE href = '/cal/near.ics'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert!(store.local_events_in(window.clone()).unwrap().len() <= 2);
        assert!(hrefs(store.local_events_in(window).unwrap()).is_empty());
    }

    #[test]
    fn a_reminder_projection_is_built_and_dropped_with_its_raw() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_with(&dir.path().join("tca.db"), MIGRATIONS).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        // Anchored to now: the projection only answers within its horizon.
        let start = Timestamp::now();
        let end = start
            .saturating_add(jiff::SignedDuration::from_secs(900))
            .unwrap();
        let stamp = |at: Timestamp| at.strftime("%Y%m%dT%H%M%SZ").to_string();
        let with_alarm = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:alarm@tca\r\nDTSTAMP:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(start),
            stamp(start),
            stamp(end)
        );
        store
            .record_server_copy(cal, "/cal/alarm.ics", None, with_alarm.as_bytes())
            .unwrap();
        let from = start
            .saturating_sub(jiff::SignedDuration::from_secs(15 * 60))
            .unwrap();
        let to = start
            .saturating_sub(jiff::SignedDuration::from_secs(5 * 60))
            .unwrap();
        let zone = TimeZone::UTC;
        let rows = store
            .reminder_projection(from, to, &zone)
            .unwrap()
            .expect("the projection answers");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].uid, "alarm@tca");
        assert_eq!(rows[0].trigger_at, start.as_second() - 10 * 60);

        // New raw bytes drop the firing and the stamp; the next query rebuilds.
        let without_alarm = with_alarm.replace(
            "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n",
            "",
        );
        store
            .record_server_copy(cal, "/cal/alarm.ics", None, without_alarm.as_bytes())
            .unwrap();
        let rows = store
            .reminder_projection(from, to, &zone)
            .unwrap()
            .expect("the projection answers");
        assert!(rows.is_empty());

        // A tombstoned resource's rows are not the week's, even if kept.
        store.tombstone(cal, "/cal/alarm.ics").unwrap();
        let rows = store
            .reminder_projection(from, to, &zone)
            .unwrap()
            .expect("the projection answers");
        assert!(rows.is_empty());
    }

    #[test]
    fn the_projection_answers_the_startup_catch_up_window() {
        // The planner asks for exactly the last 366 days at startup, a
        // moment before the query runs: that window must stay inside the
        // retention, or every startup expands the whole store instead.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_with(&dir.path().join("tca.db"), MIGRATIONS).unwrap();
        let now = Timestamp::now();
        let from = now - jiff::SignedDuration::from_secs(366 * 86_400);
        let zone = TimeZone::UTC;
        assert!(
            store
                .reminder_projection(from, now, &zone)
                .unwrap()
                .is_some()
        );
        // Further back is still outside: the retention keeps bounding it.
        let older = from - jiff::SignedDuration::from_secs(2 * 86_400);
        assert!(
            store
                .reminder_projection(older, now, &zone)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn an_unreadable_resource_does_not_disable_the_projection() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_with(&dir.path().join("tca.db"), MIGRATIONS).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        store
            .conn
            .execute(
                "INSERT INTO resources (calendar_id, href, uid, raw)
                 VALUES (?1, '/cal/broken.ics', 'broken', X'00')",
                params![cal.0],
            )
            .unwrap();
        let now = Timestamp::now();
        let rows = store
            .reminder_projection(
                now.saturating_sub(jiff::SignedDuration::from_secs(60))
                    .unwrap(),
                now.saturating_add(jiff::SignedDuration::from_secs(60))
                    .unwrap(),
                &TimeZone::UTC,
            )
            .unwrap()
            .expect("the unreadable resource is stamped, not retried forever");
        assert!(rows.is_empty());
    }

    #[test]
    fn a_midnight_timed_firing_keeps_its_occurrence_span() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_with(&dir.path().join("tca.db"), MIGRATIONS).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        let midnight = format!("{}T000000Z", Timestamp::now().strftime("%Y%m%d"))
            .parse::<Timestamp>()
            .unwrap();
        let end = midnight
            .saturating_add(jiff::SignedDuration::from_secs(3600))
            .unwrap();
        let stamp = |at: Timestamp| at.strftime("%Y%m%dT%H%M%SZ").to_string();
        let raw = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:midnight@tca\r\nDTSTAMP:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(midnight),
            stamp(midnight),
            stamp(end)
        );
        store
            .record_server_copy(cal, "/cal/midnight.ics", None, raw.as_bytes())
            .unwrap();
        let rows = store
            .reminder_projection(
                midnight
                    .saturating_sub(jiff::SignedDuration::from_secs(900))
                    .unwrap(),
                midnight
                    .saturating_add(jiff::SignedDuration::from_secs(300))
                    .unwrap(),
                &TimeZone::UTC,
            )
            .unwrap()
            .expect("the projection answers");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].start_at, Some(midnight.as_second()));
        assert_eq!(rows[0].end_at, Some(end.as_second()));
    }

    #[test]
    fn a_reminder_rebuild_is_bounded_per_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_with(&dir.path().join("tca.db"), MIGRATIONS).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        let start = Timestamp::now();
        let end = start
            .saturating_add(jiff::SignedDuration::from_secs(900))
            .unwrap();
        let stamp = |at: Timestamp| at.strftime("%Y%m%dT%H%M%SZ").to_string();
        for index in 0..33 {
            let raw = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:event{index}@tca\r\nDTSTAMP:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
                stamp(start),
                stamp(start),
                stamp(end)
            );
            store
                .record_server_copy(cal, &format!("/cal/{index}.ics"), None, raw.as_bytes())
                .unwrap();
        }
        let from = start
            .saturating_sub(jiff::SignedDuration::from_secs(15 * 60))
            .unwrap();
        let to = start
            .saturating_sub(jiff::SignedDuration::from_secs(5 * 60))
            .unwrap();
        // One read rebuilds only its budget, so it cannot answer yet.
        assert!(
            store
                .reminder_projection(from, to, &TimeZone::UTC)
                .unwrap()
                .is_none()
        );
        // The next continues from what the first stamped.
        let rows = store
            .reminder_projection(from, to, &TimeZone::UTC)
            .unwrap()
            .expect("the projection answers");
        assert_eq!(rows.len(), 33);
    }

    #[test]
    fn a_resource_the_parser_no_longer_reads_does_not_hide_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_a_pending_change(&dir.path().join("tca.db"), MIGRATIONS);
        store
            .conn
            .execute(
                "INSERT INTO resources (calendar_id, href, uid, raw)
                 SELECT calendar_id, '/cal/broken.ics', 'broken', X'00' FROM resources",
                [],
            )
            .unwrap();
        let window =
            "2026-12-14T00:00:00Z".parse().unwrap().."2026-12-15T00:00:00Z".parse().unwrap();
        let found = store.occurrences(window, &TimeZone::UTC).unwrap();
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn an_upgrade_backs_up_the_old_store_first_and_keeps_the_last_three() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let fresh = Store::open_with(&path, &[V1]).unwrap();
        fresh
            .conn
            .execute("INSERT INTO notes VALUES ('irreplaceable')", [])
            .unwrap();
        drop(fresh);
        assert!(
            backups(dir.path()).is_empty(),
            "a new store needs no backup"
        );
        let users_own = dir.path().join("tca.db.0-manual.bak");
        fs::write(&users_own, "mine").unwrap();

        let mut migrations = vec![V1];
        let upgrades = [
            "CREATE TABLE a (x)",
            "CREATE TABLE b (x)",
            "CREATE TABLE c (x)",
            "CREATE TABLE d (x)",
        ];
        for upgrade in upgrades {
            migrations.push(upgrade);
            drop(Store::open_with(&path, &migrations).unwrap());
        }

        assert!(users_own.exists(), "only tca's own backups are pruned");
        fs::remove_file(&users_own).unwrap();
        let kept = backups(dir.path());
        assert_eq!(kept.len(), 3, "{kept:?}");
        #[cfg(unix)]
        for backup in &kept {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(backup).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", backup.display());
        }
        let oldest_kept = Connection::open(&kept[0]).unwrap();
        assert_eq!(user_version(&oldest_kept).unwrap(), 2);
        let note: String = oldest_kept
            .query_row("SELECT body FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(note, "irreplaceable");
    }

    // ---- The Reminder projection's stamps (#328) ----

    /// An Event starting an hour from now, with an alarm ten minutes before.
    fn alarm_event() -> String {
        let start = Timestamp::now()
            .saturating_add(jiff::SignedDuration::from_secs(3600))
            .unwrap();
        let end = start
            .saturating_add(jiff::SignedDuration::from_secs(1800))
            .unwrap();
        let stamp = |at: Timestamp| at.strftime("%Y%m%dT%H%M%SZ").to_string();
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Standup\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(start),
            stamp(start),
            stamp(end)
        )
    }

    /// A store with one Calendar holding an Event whose alarm is due now.
    fn alarm_store() -> (tempfile::TempDir, Store, CalendarId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        store
            .record_server_copy(cal, "/cal/a.ics", None, alarm_event().as_bytes())
            .unwrap();
        (dir, store, cal)
    }

    /// The projected firings over the hours around now, as `(uid, title)`:
    /// `None` when the projection fell back instead of answering.
    fn projected(store: &Store) -> Option<Vec<(String, String)>> {
        let now = Timestamp::now();
        // A window around the alarm, ending before the Event does: a Reminder
        // whose Event already ended is not due.
        let from = now
            .saturating_add(jiff::SignedDuration::from_secs(40 * 60))
            .unwrap();
        let to = now
            .saturating_add(jiff::SignedDuration::from_secs(70 * 60))
            .unwrap();
        store
            .reminder_projection(from, to, &TimeZone::UTC)
            .unwrap()
            .map(|rows| rows.into_iter().map(|row| (row.uid, row.title)).collect())
    }

    fn reopen(dir: &tempfile::TempDir, store: Store) -> Store {
        drop(store);
        Store::open(&dir.path().join("tca.db")).unwrap()
    }

    #[test]
    fn a_projection_follows_a_server_copy_across_a_reopen() {
        let (dir, store, cal) = alarm_store();
        assert_eq!(
            projected(&store),
            Some(vec![("a@tca".into(), "Standup".into())])
        );
        store
            .record_server_copy(cal, "/cal/a.ics", None, EVENT)
            .unwrap();
        let store = reopen(&dir, store);
        assert_eq!(projected(&store), Some(vec![]));
    }

    #[test]
    fn a_projection_follows_a_local_copy_across_a_reopen() {
        let (dir, store, cal) = alarm_store();
        store
            .record_local_copy(cal, "/cal/local.ics", alarm_event().as_bytes())
            .unwrap();
        let store = reopen(&dir, store);
        assert_eq!(projected(&store).unwrap().len(), 2);
    }

    #[test]
    fn a_projection_follows_a_queued_amended_and_removed_change_across_a_reopen() {
        let (dir, store, cal) = alarm_store();
        let target = Target {
            calendar: cal,
            href: "/cal/a.ics".into(),
            recurrence_id: String::new(),
        };
        let queued = |summary: &str| serde_json::json!({"v": 1, "summary": summary});
        let change = store
            .queue_change(&target, "retitle", &queued("Queued"))
            .unwrap();
        let store = reopen(&dir, store);
        assert_eq!(
            projected(&store),
            Some(vec![("a@tca".into(), "Queued".into())])
        );
        store
            .queue_change_amending(&target, "retitle", &queued("Amended"))
            .unwrap();
        let mut store = reopen(&dir, store);
        assert_eq!(
            projected(&store),
            Some(vec![("a@tca".into(), "Amended".into())])
        );
        store.remove_change(change).unwrap();
        let store = reopen(&dir, store);
        assert_eq!(
            projected(&store),
            Some(vec![("a@tca".into(), "Standup".into())])
        );
    }

    #[test]
    fn a_projection_follows_a_tombstone_and_a_calendar_deletion_across_a_reopen() {
        let (dir, store, cal) = alarm_store();
        let mut store = store;
        store.tombstone(cal, "/cal/a.ics").unwrap();
        let mut store = reopen(&dir, store);
        assert_eq!(projected(&store), Some(vec![]));
        store.mark_calendar_gone(cal).unwrap();
        store.remove_gone_calendar(cal).unwrap();
        let store = reopen(&dir, store);
        assert_eq!(projected(&store), Some(vec![]));
    }

    #[test]
    fn a_reminder_projection_rebuild_keeps_raw_changes_actions_and_answers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let raw = alarm_event();
        let now = Timestamp::now();
        // A window around the alarm, ending before the Event does: a Reminder
        // whose Event already ended is not due.
        let from = now
            .saturating_add(jiff::SignedDuration::from_secs(40 * 60))
            .unwrap();
        let to = now
            .saturating_add(jiff::SignedDuration::from_secs(70 * 60))
            .unwrap();
        let window = |store: &Store| {
            crate::contract::get_due_reminders(
                store,
                &from.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
                &to.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
                "UTC",
            )
            .unwrap()
        };
        let before = {
            let store = Store::open(&path).unwrap();
            let account = add_account_at(&store, "me@example.org");
            let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
            store
                .record_server_copy(cal, "/cal/a.ics", None, raw.as_bytes())
                .unwrap();
            let target = Target {
                calendar: cal,
                href: "/cal/a.ics".into(),
                recurrence_id: String::new(),
            };
            store
                .queue_change(
                    &target,
                    "retitle",
                    &serde_json::json!({"v": 1, "summary": "Queued"}),
                )
                .unwrap();
            store
                .set_reminder_action(
                    cal,
                    "other@tca",
                    "",
                    from.as_second(),
                    "snooze",
                    Some(to.as_second()),
                )
                .unwrap();
            // The projection is a cache: emptied, this answers by expansion.
            store
                .conn
                .execute("DELETE FROM reminder_firings", [])
                .unwrap();
            store
                .conn
                .execute("UPDATE resources SET reminder_known = 0", [])
                .unwrap();
            window(&store)
        };
        let store = Store::open(&path).unwrap();
        let after = window(&store);
        assert_eq!(before, after);
        // A second read rebuilds nothing and answers the same.
        assert_eq!(window(&store), after);
        // Dropping the projection forces a real rebuild: still the same.
        store
            .conn
            .execute("DELETE FROM reminder_firings", [])
            .unwrap();
        store
            .conn
            .execute("UPDATE resources SET reminder_known = 0", [])
            .unwrap();
        assert_eq!(window(&store), after);
        assert_eq!(store.pending_changes().unwrap().len(), 1);
        assert_eq!(store.reminder_actions().unwrap().len(), 1);
        let cal = CalendarId::from_raw(after[0].calendar_id);
        assert_eq!(
            store.server_copy(cal, "/cal/a.ics").unwrap().unwrap().raw,
            raw.as_bytes()
        );
    }

    /// Gives `calendar` a resource, sync state and cached Time entry `entry`.
    fn add_children(store: &Store, calendar: CalendarId, entry: i64) {
        store
            .conn
            .execute_batch(&format!(
                "INSERT INTO resources (calendar_id, href, uid, raw)
                     VALUES ({c}, 'a.ics', 'a', X'00');
                 INSERT INTO calendar_sync (calendar_id, sync_token) VALUES ({c}, 't');
                 INSERT INTO time_entries (id, since, until, customer, service, billable)
                     VALUES ({entry}, 0, 1, 'Acme', 'Dev', 0);",
                c = calendar.0
            ))
            .unwrap();
    }

    /// How many resource and sync-state rows `calendar` has.
    fn children(store: &Store, calendar: CalendarId) -> [i64; 2] {
        ["resources", "calendar_sync"].map(|table| {
            store
                .conn
                .query_row(
                    &format!("SELECT count(*) FROM {table} WHERE calendar_id = ?1"),
                    [calendar.0],
                    |row| row.get(0),
                )
                .unwrap()
        })
    }

    #[test]
    fn an_old_store_keeps_its_calendars_and_never_reuses_a_removed_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let before = &MIGRATIONS[..MIGRATIONS.len() - 1];
        {
            let store = Store::open_with(&path, before).unwrap();
            let account = add_account_at(&store, "me@example.org");
            let kept = store.add_calendar(account, "/cal/work/", "Work").unwrap();
            let removed = store.add_calendar(account, "/cal/old/", "Old").unwrap();
            store.set_calendar_hidden(kept, true).unwrap();
            add_children(&store, kept, 1);
            store
                .conn
                .execute("DELETE FROM calendars WHERE id = ?1", [removed.0])
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let kept = store.all_calendars().unwrap()[0].id;
        assert_eq!(children(&store, kept), [1, 1], "child rows were lost");
        let calendars = store.all_calendars().unwrap();
        assert_eq!(calendars.len(), 1);
        assert_eq!(calendars[0].display_name, "Work");
        assert!(calendars[0].hidden);
        assert!(calendars[0].account.is_some());
        assert_eq!(calendars[0].subscription, None);
        let account = calendars[0].account.unwrap();
        let fresh = store.add_calendar(account, "/cal/new/", "New").unwrap();
        assert!(fresh.0 > calendars[0].id.0 + 1, "a removed id came back");
    }

    /// The Occurrence link is dropped, not its neighbours: the Calendar and
    /// the cached Time entry survive the upgrade, and reopening is a no-op.

    #[test]
    fn a_calendar_has_exactly_one_source() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let neither = store.conn.execute(
            "INSERT INTO calendars (href, display_name) VALUES ('', 'x')",
            [],
        );
        assert!(neither.is_err());
        let both = store.conn.execute(
            "INSERT INTO calendars (account_id, subscription_url, subscription_kind, href,
                                    display_name, read_only)
             VALUES (?1, 'https://example.org/a.ics', 'feed', '', 'x', 1)",
            [account.0],
        );
        assert!(both.is_err());
    }

    #[test]
    fn a_feed_whose_first_events_fail_to_store_leaves_its_url_free() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let url = "https://example.org/holidays.ics";
        let resources = [(
            "a@feed.ics".to_owned(),
            "a@feed".to_owned(),
            b"BEGIN:VCALENDAR".to_vec(),
        )];
        let rows = FeedRows {
            resources: &resources,
            complete: true,
            validators: &FeedValidators::default(),
        };
        // The Calendar row is written first; its Events then fail.
        store
            .conn
            .execute_batch(
                "CREATE TEMP TRIGGER refuse BEFORE INSERT ON resources
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
            )
            .unwrap();
        assert!(
            store
                .add_feed_subscription(url, "Holidays", None, &rows, Timestamp::UNIX_EPOCH)
                .is_err()
        );
        assert_eq!(store.subscription_calendar(url).unwrap(), None);
        store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
        let id = store
            .add_feed_subscription(url, "Holidays", None, &rows, Timestamp::UNIX_EPOCH)
            .unwrap();
        assert!(id.is_some());
    }

    #[test]
    fn a_feed_name_that_fails_to_store_leaves_its_snapshot_unapplied() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let empty = FeedRows {
            resources: &[],
            complete: true,
            validators: &FeedValidators::default(),
        };
        let id = store
            .add_feed_subscription(
                "https://example.org/holidays.ics",
                "Holidays",
                None,
                &empty,
                Timestamp::UNIX_EPOCH,
            )
            .unwrap()
            .unwrap();
        let resources = [(
            "a@feed.ics".to_owned(),
            "a@feed".to_owned(),
            b"BEGIN:VCALENDAR".to_vec(),
        )];
        let validators = FeedValidators {
            etag: Some("\"v2\"".into()),
            last_modified: None,
        };
        store
            .conn
            .execute_batch(
                "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF display_name ON calendars
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
            )
            .unwrap();
        assert!(
            store
                .apply_feed_snapshot(id, &resources, true, &validators, Some("Days off"))
                .is_err()
        );
        // Neither the Events nor the validators landed, so the next
        // refresh fetches the body again rather than getting a 304.
        let stored: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM resources WHERE calendar_id = ?1",
                [id.0],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, 0);
        assert_eq!(
            store.feed_validators(id).unwrap(),
            FeedValidators::default()
        );
    }

    #[test]
    fn a_subscription_url_is_subscribed_once_and_stays_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let url = "https://example.org/holidays.ics";
        let id = store
            .add_subscription(url, SubscriptionKind::Feed, "Holidays", None)
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .add_subscription(url, SubscriptionKind::Feed, "Again", None)
                .unwrap(),
            None
        );
        let calendar = store.calendar(id).unwrap().unwrap();
        assert_eq!(calendar.account, None);
        assert!(calendar.read_only);
        let subscription = calendar.subscription.unwrap();
        assert_eq!(subscription.url, url);
        assert_eq!(subscription.kind, SubscriptionKind::Feed);
        assert!(!store.set_calendar_read_only(id, false).unwrap());
        assert!(store.calendar(id).unwrap().unwrap().read_only);
        add_children(&store, id, 1);
        assert!(store.remove_subscription(id).unwrap());
        assert!(store.calendar(id).unwrap().is_none());
        // Its Events and sync state go with it.
        assert_eq!(children(&store, id), [0, 0]);
    }

    #[test]
    fn a_calendar_reminder_change_or_read_only_flip_invalidates_only_that_calendar() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let mut calendars = Vec::new();
        for href in ["/cal/one/", "/cal/two/"] {
            store
                .conn
                .execute(
                    "INSERT INTO calendars (account_id, href, display_name)
                     VALUES (?1, ?2, 'Calendar')",
                    params![account.0, href],
                )
                .unwrap();
            let cal = CalendarId(store.conn.last_insert_rowid());
            store
                .conn
                .execute(
                    "INSERT INTO resources (calendar_id, href, uid, raw, reminder_known)
                     VALUES (?1, 'e.ics', 'event@tca', x'00', 1)",
                    [cal.0],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO reminder_firings
                     (calendar_id, href, uid, recurrence_id, trigger_at, title, cancelled)
                     VALUES (?1, 'e.ics', 'event@tca', '', 0, 'Event', 0)",
                    [cal.0],
                )
                .unwrap();
            calendars.push(cal);
        }
        let known = |cal: CalendarId| -> i64 {
            store
                .conn
                .query_row(
                    "SELECT reminder_known FROM resources WHERE calendar_id = ?1",
                    [cal.0],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let firings = |cal: CalendarId| -> i64 {
            store
                .conn
                .query_row(
                    "SELECT count(*) FROM reminder_firings WHERE calendar_id = ?1",
                    [cal.0],
                    |row| row.get(0),
                )
                .unwrap()
        };

        // A setting change re-projects just its Calendar.
        assert!(
            store
                .set_calendar_reminder(
                    calendars[0],
                    CalendarReminder {
                        timed: Some(15),
                        ..CalendarReminder::default()
                    }
                )
                .unwrap()
        );
        assert_eq!(known(calendars[0]), 0);
        assert_eq!(firings(calendars[0]), 0);
        assert_eq!(known(calendars[1]), 1);
        assert_eq!(firings(calendars[1]), 1);

        // A real read-only flip through discovery does the same.
        store
            .conn
            .execute(
                "UPDATE resources SET reminder_known = 1 WHERE calendar_id = ?1",
                [calendars[0].0],
            )
            .unwrap();
        store
            .refresh_calendar(account, "/cal/one/", "Calendar", true)
            .unwrap();
        assert_eq!(known(calendars[0]), 0);

        // An unchanged flag invalidates nothing.
        store
            .conn
            .execute(
                "UPDATE resources SET reminder_known = 1 WHERE calendar_id = ?1",
                [calendars[0].0],
            )
            .unwrap();
        store
            .refresh_calendar(account, "/cal/one/", "Renamed", true)
            .unwrap();
        assert_eq!(known(calendars[0]), 1);
    }
}
