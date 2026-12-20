// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The core ↔ UI contract (ADR 0007): what crosses IPC, and the functions
//! the Tauri commands wrap. Reads return fully joined data; mutations are
//! applied by the core (a Pending change) before they return; events only
//! say what to re-pull.
//!
//! Nothing internal crosses: no raw iCalendar, hrefs, ETags, sync tokens or
//! intent payloads. An Occurrence is addressed by [`OccurrenceId`], and the
//! core resolves it to the resource it lives in.

use std::{
    collections::{HashMap, HashSet},
    fmt,
};

use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};
use serde::{Deserialize, Serialize};

use crate::{
    account::account_addresses,
    ical::{
        CalendarReminder, Changes, Edit, EditError, EventClass, EventResource, Kind, Placed,
        Recurrence, RecurrenceChange, RecurrenceEnd, RecurrenceView, When,
    },
    pending::{self, PendingError},
    store::{
        AccountId, CalendarId, ChangeState, LocalEvent, PendingChange, Store, StoreError,
        StoredAbsence, StoredAccount, StoredCalendar, StoredReminderAction, StoredReminderFiring,
        StoredTimeCustomerColor, StoredTimeEntry, Target,
    },
};

/// The longest range [`get_range`] answers, in days: a leap year.
const MAX_RANGE_DAYS: i32 = 366;

/// How far from its identity an Override may have moved and still be
/// found by [`get_occurrence`].
const OVERRIDE_REACH_DAYS: i64 = 400;

/// The named events the core emits. Each carries scope only; the UI
/// re-pulls what it shows after it.
pub mod events {
    pub const CALENDAR_CHANGED: &str = "calendarChanged";
    pub const SYNC_STATUS_CHANGED: &str = "syncStatusChanged";
    pub const SYNC_OUTCOME: &str = "syncOutcome";
    pub const PENDING_CHANGED: &str = "pendingChanged";
    pub const TIME_ENTRIES_CHANGED: &str = "timeEntriesChanged";
    pub const CLOCKODO_CHANGED: &str = "clockodoChanged";
    pub const REMINDER_FIRED: &str = "reminderFired";
    pub const STARTUP_REMINDERS_READY: &str = "startupRemindersReady";
    pub const OPEN_OCCURRENCE: &str = "openOccurrence";
    /// A summary notification was tapped: its id, to ask for its Reminders.
    pub const OPEN_REMINDERS: &str = "openReminders";
    pub const DISPLAY_ZONE_CHANGED: &str = "displayZoneChanged";
    pub const ICS_OPENED: &str = "icsOpened";
}

/// `calendarChanged`'s payload: the Calendars whose Occurrences changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarChanged {
    pub calendar_ids: Vec<i64>,
}

/// `syncStatusChanged`'s payload and `sync_activity`'s answer: the live
/// Sync activity snapshot, so the UI can show which sources are working and
/// how far the known Calendar work plan has come.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncActivity {
    /// Whether any Account worker is running, Account-level phases included.
    pub active: bool,
    /// The Calendars with work in flight right now.
    pub calendar_ids: Vec<i64>,
    /// Whether Time entries are being refreshed, for any range.
    pub time_tracking: bool,
    /// The known Calendar work units for the active sync work; `None` while
    /// the plan is not known yet (discovery, re-list, a run before its loop).
    pub planned: Option<u32>,
    /// How many planned units have finished.
    pub completed: u32,
}

/// `syncOutcome`'s payload: Calendar lifecycle changes and failures from one Account sync.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncOutcome {
    pub accounts: Vec<crate::sync::AccountSyncReport>,
}

/// What every failed command answers with: a kind to branch on and a
/// message to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub kind: ErrorKind,
    pub message: String,
}

/// The closed set of error kinds (ADR 0007). `internal` is the one kind
/// the ADR doesn't list: a store or runtime failure nothing the user did
/// caused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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

impl ApiError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub(crate) fn validation(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Validation, message)
    }

    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, message)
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

/// Addresses one Occurrence: its Calendar, its Event's UID, and its
/// identity within a Series (`null` for a one-off Event, or for the whole
/// Event where a result says so).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OccurrenceId {
    pub calendar_id: i64,
    pub uid: String,
    pub recurrence_id: Option<String>,
}

/// Which Occurrences of a Series an edit reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    ThisOne,
    ThisAndFollowing,
    All,
}

/// A point in time as the UI gets it: a timed value, or a plain date for
/// an All-day Event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Moment {
    Timed(ZonedTime),
    /// `YYYY-MM-DD`; an All-day end is exclusive.
    Date(String),
}

/// A timed value: the wall clock it was written on, that clock's zone
/// (`null` for Floating time) and the instant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZonedTime {
    /// `YYYY-MM-DDTHH:MM:SS` on the Event's own clock.
    pub local: String,
    pub zone_id: Option<String>,
    /// RFC 3339 in UTC.
    pub instant_utc: String,
}

/// A timed endpoint edit: a wall-clock string, or an exact zoned instant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TimeEdit {
    Wall(String),
    Zoned(ZonedTime),
}

impl From<&str> for TimeEdit {
    fn from(value: &str) -> Self {
        Self::Wall(value.to_owned())
    }
}

impl From<String> for TimeEdit {
    fn from(value: String) -> Self {
        Self::Wall(value)
    }
}

/// One Occurrence as the week view shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OccurrenceView {
    pub id: OccurrenceId,
    pub title: String,
    /// The Occurrence's description, when it has one: the week card shows
    /// it without asking for the detail.
    pub description: Option<String>,
    /// The Occurrence's Categories, in written order: the week card shows
    /// them as dots and the popover as chips.
    pub categories: Vec<String>,
    /// Its effective CLASS: its own, else the Series', else Public.
    pub class: EventClass,
    pub all_day: bool,
    pub start: Moment,
    pub end: Moment,
    pub is_series: bool,
    /// The Series' first Occurrence: "this and following" would be
    /// identical to "all" there, so it is not offered (decision #8).
    pub is_first: bool,
    pub is_override: bool,
    pub is_invitation: bool,
    /// Written in a zone other than the Display zone.
    pub foreign_zone: bool,
    /// tca may not change it: its Calendar is read-only or gone, or only
    /// a Reply (and Reminders) may change it in v1.
    pub read_only: bool,
    /// The read-only cause is a Read-only Calendar, not the Event itself.
    pub calendar_read_only: bool,
    /// The read-only cause is a Disabled (dormant) Calendar.
    pub calendar_disabled: bool,
    /// An Invitation the user declined: not planned time.
    pub declined: bool,
    pub pending: bool,
    pub conflict: bool,
    /// The Time entry booked from it, while that entry is cached.
    pub tracked_entry_id: Option<i64>,
}

/// Whether a Reminder firing at its trigger is held back by what was
/// recorded for it in any Calendar holding the Event, the copies being one
/// Reminder: dismissed or shown already, or snoozed past `to`. A due
/// Snooze is delivered by its own pass.
fn held_back(
    actions: &[StoredReminderAction],
    uid: &str,
    recurrence_id: &str,
    trigger_at: i64,
    to: Timestamp,
) -> bool {
    actions.iter().any(|action| {
        action.uid == uid
            && action.recurrence_id == recurrence_id
            && action.trigger_at == trigger_at
            && match action.action.as_str() {
                "dismiss" | "fired" => true,
                "snooze" => action
                    .snooze_until
                    .is_some_and(|until| second_at_or_after(until, to)),
                _ => false,
            }
    })
}

/// What makes two Calendars' Reminders one: the Event's UID, the
/// Occurrence and the trigger.
type ReminderKey = (String, Option<String>, i64);

/// The due Reminders found so far, one per [`ReminderKey`] whichever
/// Calendars hold copies of the Event.
struct OneCopyEach {
    found: Vec<ReminderView>,
    at: HashMap<ReminderKey, usize>,
    hidden: HashSet<CalendarId>,
}

impl OneCopyEach {
    /// None found yet, among `calendars`' copies.
    fn new(calendars: &[StoredCalendar]) -> Self {
        Self {
            found: Vec::new(),
            at: HashMap::new(),
            hidden: calendars
                .iter()
                .filter(|calendar| calendar.hidden)
                .map(|calendar| calendar.id)
                .collect(),
        }
    }

    /// Adds `view` unless its Reminder is already found; a copy in a
    /// visible Calendar replaces one found in a hidden Calendar.
    fn keep(&mut self, key: ReminderKey, view: ReminderView) {
        match self.at.get(&key) {
            Some(&at) => {
                let hidden = &self.hidden;
                let is_hidden =
                    |view: &ReminderView| hidden.contains(&CalendarId::from_raw(view.calendar_id));
                if is_hidden(&self.found[at]) && !is_hidden(&view) {
                    self.found[at] = view;
                }
            }
            None => {
                self.at.insert(key, self.found.len());
                self.found.push(view);
            }
        }
    }
}

/// One desktop Reminder due in a wall-clock planning window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderView {
    pub calendar_id: i64,
    pub uid: String,
    pub recurrence_id: Option<String>,
    pub trigger_at: String,
    pub title: String,
    pub location: Option<String>,
    pub meeting_url: Option<String>,
    pub start_at: Option<String>,
    pub end_at: Option<String>,
}

/// [`get_range`]'s question. Dates are in the Display zone; both ends are
/// included.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RangeQuery {
    pub from_date: String,
    pub to_date: String,
    /// The Calendars to show; empty means none.
    pub calendar_ids: Vec<i64>,
    /// An IANA zone name, from `Intl`.
    pub display_zone: String,
    pub include_time_entries: bool,
}

/// A Time entry in the lane, read-only: a span of work in the Time
/// tracker, clipped to the range asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeCustomerColorView {
    pub customer_id: i64,
    pub customer: String,
    pub clockodo_color: Option<i64>,
    pub override_color: Option<i64>,
    pub color_code: Option<i64>,
}

/// An un-clipped snapshot the UI opened before editing a Time entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

/// A spelling suggestion from the optional local model (ADR 0009): the
/// span it replaces, as character indices into the submitted text, and the
/// replacement. Structural validity is the contract; correctness is not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpellingSuggestion {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

/// An Absence's approval status in the Time tracker (#128), as the
/// tracker assigned it: tca never sends one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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
#[derive(Clone, Debug, PartialEq, Serialize)]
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

/// [`get_range`]'s answer.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RangeView {
    pub occurrences: Vec<OccurrenceView>,
    /// Left out when the lane wasn't asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_entries: Option<Vec<TimeEntryView>>,
    /// The connected login's Absences overlapping the range (#128).
    /// Left out with the Time entries, when tracking wasn't asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absences: Option<Vec<AbsenceView>>,
}

/// An organizer, as the popover shows them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonView {
    pub email: String,
    pub name: Option<String>,
}

/// An attendee, as the popover shows them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttendeeView {
    pub email: String,
    pub name: Option<String>,
    pub partstat: Partstat,
    /// The user, by their Account's login address.
    pub is_me: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Partstat {
    NeedsAction,
    Accepted,
    Declined,
    Tentative,
    Delegated,
    Unknown,
}

/// Where the user's most recent Reply stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplyState {
    Pending,
    Sent,
    Failed,
}

/// [`get_occurrence`]'s answer: everything the popover shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OccurrenceDetail {
    pub occurrence: OccurrenceView,
    pub calendar_name: String,
    pub location: Option<String>,
    pub description: Option<String>,
    /// The zone the Event was written in; `null` for Floating and All-day.
    pub original_zone: Option<String>,
    pub organizer: Option<PersonView>,
    pub attendees: Vec<AttendeeView>,
    /// `null` until the user has replied.
    pub reply_state: Option<ReplyState>,
    /// Whether a Reply can be delivered for this Invitation: the Account's
    /// server schedules, and the user's line doesn't ask the client to send.
    pub reply_supported: bool,
    pub reminders: Vec<i64>,
    /// The Reminders that will fire for this Occurrence, as the popover
    /// lists them: the Event's own, or its Read-only Calendar's (#375),
    /// already resolved so the UI does not re-derive the rule.
    pub reminder_plan: Vec<PlannedReminder>,
    /// How the Event repeats: a summary always, and the structured rule
    /// when the editor can represent it.
    pub recurrence: RecurrenceView,
    pub meeting_url: Option<String>,
}

/// One Reminder in an Occurrence's plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedReminder {
    /// Minutes before the start, or relative to an All-day Occurrence's
    /// midnight, as the Calendar stores them.
    pub minutes: i64,
    /// It comes from the Calendar, not the Event's own VALARM.
    pub from_calendar: bool,
}

/// What a core-applied mutation did. The change is queued; the push
/// follows asynchronously.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MutationResult {
    /// The addressed Occurrence(s) as they now are.
    pub upserted: Vec<OccurrenceView>,
    /// Occurrences gone; a `null` `recurrenceId` means every Occurrence
    /// of that Event.
    pub removed: Vec<OccurrenceId>,
}

/// [`preview_ics_import`]'s answer: what an `.ics` file holds, before
/// anything is written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub events: Vec<ImportPreviewEvent>,
    pub skipped: Vec<ImportSkipped>,
}

/// One importable Event in a preview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewEvent {
    pub uid: String,
    /// `""` when the file has no summary.
    pub summary: String,
    pub all_day: bool,
    /// Whether its Primary repeats: a Series with its Overrides.
    pub series: bool,
    /// `YYYY-MM-DD` for an All-day Event, else `YYYY-MM-DDTHH:MM` wall
    /// clock in the Display zone.
    pub start: String,
    pub end: String,
}

/// Something a file held that an import leaves out, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSkipped {
    pub summary: Option<String>,
    pub reason: String,
}

/// [`import_ics`]'s answer: what landed as Pending Creates and what did not.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub imported: Vec<ImportedEvent>,
    pub skipped: Vec<ImportSkipped>,
}

/// One Event an import queued.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedEvent {
    pub uid: String,
    pub summary: String,
    pub href: String,
}

/// A Calendar, as the UI lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarView {
    pub id: i64,
    /// The owning Account; `null` for a Subscription's Calendar.
    pub account_id: Option<i64>,
    /// The owning Subscription; `null` for an Account's Calendar.
    pub subscription: Option<SubscriptionView>,
    /// The name to show everywhere: the local Display name when set,
    /// else the server name.
    pub name: String,
    /// The server-given name, for when the two differ.
    pub server_name: String,
    /// The locally set Display name, or `null` to show the server name.
    pub display_name_override: Option<String>,
    /// The Reminder offset new Events start with, in minutes before the
    /// start (`null`: no default). A local preference, never on the server.
    pub default_reminder: Option<i64>,
    /// A Read-only Calendar's own Reminder for timed Events, in minutes
    /// before the start (`null`: off). Kept locally, never written.
    pub calendar_reminder_timed: Option<i64>,
    /// Its own Reminder for All-day Events, in minutes relative to the
    /// Occurrence's midnight (`null`: off).
    pub calendar_reminder_all_day: Option<i64>,
    /// Its Events ignore the source's own Reminders.
    pub source_reminders_silenced: bool,
    pub gone: bool,
    /// Switched off: dormant, with Events and unsynced changes held.
    pub disabled: bool,
    /// The server grants the user no write to it.
    pub read_only: bool,
    /// The Calendar's stored colour, one of the picker's swatches.
    pub color: String,
    /// The user hid it from the week view.
    pub hidden: bool,
    /// The one default Calendar for new Events (#238), across Accounts.
    pub is_default: bool,
}

/// The Subscription a Calendar belongs to, as Accounts shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionView {
    /// The normalized URL: the Subscription's identity.
    pub url: String,
    /// `feed` or `caldav`.
    pub kind: &'static str,
    /// When a refresh last succeeded (RFC 3339), if ever.
    pub last_refresh: Option<String>,
    /// Why the last refresh failed; `null` after a success. Names the
    /// host, never the URL.
    pub last_error: Option<String>,
}

/// One Category's local display colour, as Accounts lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryColorView {
    pub name: String,
    pub color: String,
}

/// A Pending change, as the status list shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingChangeView {
    pub change_id: i64,
    pub occurrence_id: Option<OccurrenceId>,
    /// `create`, `retitle`, `edit`, `reply`, `delete`, `split` or `unknown`.
    pub kind: String,
    /// `pending`, `conflict` or `reverted`.
    pub state: &'static str,
    pub conflict_reason: Option<String>,
    pub title: Option<String>,
    pub attempts: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    pub account_id: i64,
    pub email_address: String,
    pub needs_login: bool,
    pub pending: u32,
    pub conflicts: u32,
    pub reverted: u32,
}

/// Where sync stands, overall and per Account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub pending: u32,
    pub conflicts: u32,
    pub accounts: Vec<AccountStatus>,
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

/// Whether the whole second `at` lies at or after `to`. The window end can
/// carry a fraction of a second, and `to.as_second()` would then wrongly
/// exclude the second it falls in.
fn second_at_or_after(at: i64, to: Timestamp) -> bool {
    Timestamp::from_second(at).is_ok_and(|at| at >= to)
}

fn reminder_span(
    local: &LocalEvent,
    recurrence_id: &str,
    display: &TimeZone,
    _from: Timestamp,
    to: Timestamp,
) -> Option<(Timestamp, Timestamp)> {
    if recurrence_id.is_empty() {
        let (start, end) = local.event.times()?;
        return Some((
            Timestamp::from_second(start).ok()?,
            Timestamp::from_second(end).ok()?,
        ));
    }
    let before = to - jiff::SignedDuration::from_secs(366 * 24 * 60 * 60);
    let after = to + jiff::SignedDuration::from_secs(366 * 24 * 60 * 60);
    local
        .event
        .placed(before..after, display)
        .into_iter()
        .find_map(|placed| {
            let found = placed.recurrence_id.as_deref().unwrap_or_default();
            if found.trim_end_matches('Z') != recurrence_id.trim_end_matches('Z') {
                return None;
            }
            match placed.occurrence.when {
                When::Timed { start, end } => Some((start, end)),
                When::AllDay { start, end } => {
                    let midnight = |date: jiff::civil::Date| {
                        date.to_zoned_datetime(display.clone())
                            .ok()
                            .map(|zoned| zoned.timestamp())
                    };
                    Some((midnight(start)?, midnight(end)?))
                }
            }
        })
}

fn meeting_url(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    for line in text.lines() {
        let upper = line.to_ascii_uppercase();
        if !upper.starts_with("CONFERENCE:")
            && !upper.starts_with("URL:")
            && !upper.starts_with("LOCATION:")
            && !upper.starts_with("DESCRIPTION:")
        {
            continue;
        }
        for part in line.split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';')) {
            let candidate = part.trim_end_matches([')', ']', '>', '.', '\"', '\'']);
            let lower = candidate.to_ascii_lowercase();
            if lower.starts_with("https://")
                && (lower.contains("meet.jitsi")
                    || lower.contains("jitsi")
                    || lower.contains("teams.microsoft.com")
                    || lower.contains("teams.live.com"))
            {
                return Some(candidate.to_owned());
            }
        }
    }
    None
}

/// Desktop Reminders due in `[from_instant, to_instant)`, planned from
/// the local view so Pending edits are included.
pub fn get_due_reminders(
    store: &Store,
    from_instant: &str,
    to_instant: &str,
    zone_name: &str,
) -> Result<Vec<ReminderView>, ApiError> {
    ReminderSource::read(store, from_instant, to_instant, zone_name)?.due()
}

/// Whether `reminder` would still be planned now: its Calendar is live and
/// the Event's current policy (its own alarms, the Calendar Reminder, a
/// silence) still fires that trigger for its Occurrence. The planner checks
/// this again under the lock it settles with, so a save landing between
/// planning and dispatch cannot surface a withdrawn Reminder.
pub fn reminder_still_planned(
    store: &Store,
    reminder: &ReminderView,
    zone_name: &str,
) -> Result<bool, ApiError> {
    let calendar = CalendarId::from_raw(reminder.calendar_id);
    let Some(stored) = store.calendar(calendar)? else {
        return Ok(false);
    };
    if stored.gone || stored.disabled {
        return Ok(false);
    }
    let Some(local) = store.local_event(calendar, &reminder.uid)? else {
        return Ok(false);
    };
    let recurrence_id = reminder.recurrence_id.as_deref().unwrap_or("");
    if local.event.occurrence_cancelled(recurrence_id) {
        return Ok(false);
    }
    // A declined Invitation is not planned either, as both due paths decide.
    let mut me = Vec::new();
    if let Some(account) = stored.account
        && let Some(one) = store.accounts()?.into_iter().find(|one| one.id == account)
    {
        me = account_addresses(&one);
    }
    let people = local.event.people(recurrence_id);
    if people.attendees.iter().any(|attendee| {
        attendee.is_me(&me)
            && attendee
                .partstat
                .as_deref()
                .is_some_and(|partstat| partstat.eq_ignore_ascii_case("DECLINED"))
    }) {
        return Ok(false);
    }
    let Ok(trigger) = reminder.trigger_at.parse::<Timestamp>() else {
        return Ok(false);
    };
    let display = display_zone(zone_name)?;
    Ok(local
        .event
        .reminders_with_calendar(
            trigger..trigger + SignedDuration::from_secs(1),
            &display,
            stored.reminder_in_effect(),
        )
        .iter()
        .any(|planned| planned.recurrence_id.as_deref().unwrap_or("") == recurrence_id))
}

/// What Reminder planning reads from the store, taken once: a plan over a
/// long window (the startup catch-up spans a year) expands every Event, and
/// must not hold the store for that whole time.
pub struct ReminderSource {
    accounts: Vec<StoredAccount>,
    calendars: Vec<StoredCalendar>,
    actions: Vec<StoredReminderAction>,
    /// Every Event when the projection could not answer; when it could,
    /// only the Events a projected query needs (due firings and snoozes).
    events: Vec<LocalEvent>,
    /// Exact firings from the derived projection (#265), when it answered.
    projected: Option<Vec<StoredReminderFiring>>,
    /// The request the source was read for: `due` answers exactly this,
    /// never a later one the Display zone or clock moved under it.
    from: Timestamp,
    to: Timestamp,
    display: TimeZone,
}

impl ReminderSource {
    pub fn read(
        store: &Store,
        from_instant: &str,
        to_instant: &str,
        zone_name: &str,
    ) -> Result<Self, ApiError> {
        let from: Timestamp = from_instant
            .parse()
            .map_err(|err| ApiError::validation(format!("bad from instant: {err}")))?;
        let to: Timestamp = to_instant
            .parse()
            .map_err(|err| ApiError::validation(format!("bad to instant: {err}")))?;
        let display = display_zone(zone_name)?;
        let accounts = store.accounts()?;
        let calendars = store.all_calendars()?;
        let actions = store.reminder_actions()?;
        // The projection is a cache: if indexing it fails, the canonical
        // expansion below is still a correct answer and must run.
        let projected = store
            .reminder_projection(from, to, &display)
            .unwrap_or(None);
        let events = match &projected {
            Some(firings) => {
                let enabled: HashSet<i64> = calendars
                    .iter()
                    // Hidden is view-only (ADR 0007): it still reminds.
                    .filter(|calendar| !calendar.gone && !calendar.disabled)
                    .map(|calendar| calendar.id.raw())
                    .collect();
                let mut events = Vec::new();
                let mut seen_hrefs = HashSet::new();
                let mut seen_uids = HashSet::new();
                for firing in firings
                    .iter()
                    .filter(|firing| enabled.contains(&firing.calendar.raw()))
                {
                    if !seen_hrefs.insert((firing.calendar, firing.href.clone())) {
                        continue;
                    }
                    if let Some(local) = store.local_event_at(firing.calendar, &firing.href)? {
                        events.push(local);
                    }
                }
                // The firings' Events already stand for these identities:
                // a Snooze for one of them is not a second copy to load.
                seen_uids.extend(
                    events
                        .iter()
                        .map(|local| (local.calendar, local.event.uid().to_owned())),
                );
                // A Snooze is resolved by identity even when its Occurrence
                // is outside the window.
                for action in &actions {
                    if action.action != "snooze" {
                        continue;
                    }
                    let Some(until) = action.snooze_until else {
                        continue;
                    };
                    if until < from.as_second()
                        || until >= to.as_second()
                        || !enabled.contains(&action.calendar.raw())
                    {
                        continue;
                    }
                    if !seen_uids.insert((action.calendar, action.uid.clone())) {
                        continue;
                    }
                    if let Some(local) = store.local_event(action.calendar, &action.uid)? {
                        events.push(local);
                    }
                }
                events
            }
            None => store.local_events()?,
        };
        Ok(Self {
            accounts,
            calendars,
            actions,
            events,
            projected,
            from,
            to,
            display,
        })
    }

    /// The Reminders due in the window this source was read for.
    pub fn due(&self) -> Result<Vec<ReminderView>, ApiError> {
        self.due_in(self.from, self.to)
    }

    /// The Reminders due in `[from, to)`, planned over the same snapshot:
    /// the planner asks twice per tick, once for the window it delivers and
    /// once for the look-ahead that decides when to wake next. A range
    /// extending past the one the source was read for is clamped to it.
    pub fn due_in(&self, from: Timestamp, to: Timestamp) -> Result<Vec<ReminderView>, ApiError> {
        self.due_in_ending_by(from, to, to)
    }

    /// `due_in` with a separate Event expiry: `[from, to)` selects the
    /// Reminders, while `ended_by` decides which Events count as over. The
    /// planner wakes for a trigger at the end of its window and passes the
    /// instant it woke, not the extended end, so an Event ending in the
    /// trigger second still has its trigger delivered. The look-ahead passes
    /// its start, so an Event ending within it does not hide a trigger that
    /// would still be delivered at its own second.
    pub fn due_in_ending_by(
        &self,
        from: Timestamp,
        to: Timestamp,
        ended_by: Timestamp,
    ) -> Result<Vec<ReminderView>, ApiError> {
        // The snapshot only holds what was read: never plan past its end,
        // however the caller rounds the window.
        let to = to.min(self.to);
        let display = self.display.clone();

        let mut addresses = HashMap::new();
        for account in &self.accounts {
            addresses.insert(account.id, account_addresses(account));
        }
        let mut calendars = HashMap::new();
        for calendar in &self.calendars {
            if !calendar.gone && !calendar.disabled {
                calendars.insert(
                    calendar.id,
                    calendar
                        .account
                        .and_then(|account| addresses.get(&account))
                        .cloned()
                        .unwrap_or_default(),
                );
            }
        }
        // A Read-only Calendar's own Reminder applies to its Events, the
        // same rule the projection follows (#375).
        let calendar_reminders: HashMap<CalendarId, CalendarReminder> = self
            .calendars
            .iter()
            .filter(|calendar| !calendar.gone && !calendar.disabled)
            .map(|calendar| (calendar.id, calendar.reminder_in_effect()))
            .collect();

        // One Reminder per Event, Occurrence and trigger, whichever
        // Calendars hold copies: the copy in a visible Calendar is shown,
        // and settling it settles them all.
        let mut found = OneCopyEach::new(&self.calendars);
        let actions = &self.actions;
        for action in actions {
            if action.action != "snooze" {
                continue;
            }
            // Dismissed in any Calendar holding the Event: every copy's
            // Snooze stays quiet.
            if actions.iter().any(|other| {
                other.action == "dismiss"
                    && other.uid == action.uid
                    && other.recurrence_id == action.recurrence_id
                    && other.trigger_at == action.trigger_at
            }) {
                continue;
            }
            let Some(until) = action.snooze_until else {
                continue;
            };
            if until < from.as_second() || second_at_or_after(until, to) {
                continue;
            }
            let Some(local) = self.events.iter().find(|local| {
                local.calendar == action.calendar
                    && local.event.uid() == action.uid
                    && calendars.contains_key(&local.calendar)
            }) else {
                continue;
            };
            let recurrence_id = action.recurrence_id.as_str();
            if local.event.occurrence_cancelled(recurrence_id) {
                continue;
            }
            // A Snooze is an action on a Reminder: a trigger the current
            // policy no longer plans (its source silenced, its Calendar
            // Reminder changed) must not notify again. The action row stays,
            // so it also stays quiet.
            let calendar_reminder = self
                .calendars
                .iter()
                .find(|calendar| calendar.id == local.calendar)
                .map(|calendar| calendar.reminder_in_effect())
                .unwrap_or_default();
            let Ok(trigger) = Timestamp::from_second(action.trigger_at) else {
                continue;
            };
            let still_planned = local
                .event
                .reminders_with_calendar(
                    trigger..trigger + SignedDuration::from_secs(1),
                    &display,
                    calendar_reminder,
                )
                .iter()
                .any(|planned| planned.recurrence_id.as_deref().unwrap_or("") == recurrence_id);
            if !still_planned {
                continue;
            }
            if let Some(me) = calendars.get(&local.calendar) {
                let people = local.event.people(recurrence_id);
                if people.attendees.iter().any(|attendee| {
                    attendee.is_me(me)
                        && attendee
                            .partstat
                            .as_deref()
                            .is_some_and(|partstat| partstat.eq_ignore_ascii_case("DECLINED"))
                }) {
                    continue;
                }
            }
            let span = reminder_span(local, recurrence_id, &display, from, to);
            if let Some((_, end)) = span {
                if end <= ended_by {
                    continue;
                }
            } else if local
                .event
                .times()
                .and_then(|(_, end)| Timestamp::from_second(end).ok())
                .is_some_and(|end| end <= ended_by)
            {
                continue;
            }
            let key = (
                action.uid.clone(),
                (!action.recurrence_id.is_empty()).then(|| action.recurrence_id.clone()),
                action.trigger_at,
            );
            found.keep(key, action_view(local, action, span));
        }
        if let Some(projected) = &self.projected {
            // Serializing an Event costs as much as parsing it: once per
            // resource, however many of its firings are due.
            let mut meetings: HashMap<(i64, &str), Option<String>> = HashMap::new();
            for firing in projected {
                // The projection was queried for the source's whole window;
                // this pass may ask for a narrower one.
                if firing.trigger_at < from.as_second() || second_at_or_after(firing.trigger_at, to)
                {
                    continue;
                }
                let Some(me) = calendars.get(&firing.calendar) else {
                    continue;
                };
                let Some(local) = self
                    .events
                    .iter()
                    .find(|local| local.calendar == firing.calendar && local.href == firing.href)
                else {
                    continue;
                };
                let recurrence_id = firing.recurrence_id.as_str();
                if firing.cancelled || local.event.occurrence_cancelled(recurrence_id) {
                    continue;
                }
                let people = local.event.people(recurrence_id);
                if people.attendees.iter().any(|attendee| {
                    attendee.is_me(me)
                        && attendee
                            .partstat
                            .as_deref()
                            .is_some_and(|partstat| partstat.eq_ignore_ascii_case("DECLINED"))
                }) {
                    continue;
                }
                if held_back(actions, &firing.uid, recurrence_id, firing.trigger_at, to) {
                    continue;
                }
                if firing.end_at.is_some_and(|end| end <= ended_by.as_second()) {
                    continue;
                }
                let key = (
                    firing.uid.clone(),
                    (!recurrence_id.is_empty()).then(|| recurrence_id.to_owned()),
                    firing.trigger_at,
                );
                let at = |seconds: Option<i64>| {
                    seconds
                        .and_then(|seconds| Timestamp::from_second(seconds).ok())
                        .map(|at| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
                };
                found.keep(
                    key,
                    ReminderView {
                        calendar_id: firing.calendar.raw(),
                        uid: firing.uid.clone(),
                        recurrence_id: (!recurrence_id.is_empty())
                            .then(|| recurrence_id.to_owned()),
                        trigger_at: Timestamp::from_second(firing.trigger_at)
                            .ok()
                            .map(|at| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
                            .unwrap_or_default(),
                        title: firing.title.clone(),
                        location: firing.location.clone(),
                        meeting_url: meetings
                            .entry((firing.calendar.raw(), firing.href.as_str()))
                            .or_insert_with(|| meeting_url(&local.event.to_bytes()))
                            .clone(),
                        start_at: at(firing.start_at),
                        end_at: at(firing.end_at),
                    },
                );
            }
        } else {
            for local in &self.events {
                let Some(me) = calendars.get(&local.calendar) else {
                    continue;
                };
                let reminders = local.event.reminders_with_calendar(
                    from..to,
                    &display,
                    calendar_reminders
                        .get(&local.calendar)
                        .copied()
                        .unwrap_or_default(),
                );
                if reminders.is_empty() {
                    continue;
                }
                // Serializing the Event costs as much as parsing it; read it
                // once per Event, and only if a Reminder is actually shown.
                let mut meeting: Option<Option<String>> = None;
                for reminder in reminders {
                    let recurrence_id = reminder.recurrence_id.as_deref().unwrap_or("");
                    if local.event.occurrence_cancelled(recurrence_id) {
                        continue;
                    }
                    let people = local.event.people(recurrence_id);
                    if people.attendees.iter().any(|attendee| {
                        attendee.is_me(me)
                            && attendee
                                .partstat
                                .as_deref()
                                .is_some_and(|partstat| partstat.eq_ignore_ascii_case("DECLINED"))
                    }) {
                        continue;
                    }
                    // A settled Reminder (shown, dismissed) needs no span: the
                    // expansion below may walk the whole Series.
                    if held_back(
                        actions,
                        local.event.uid(),
                        recurrence_id,
                        reminder.at.as_second(),
                        to,
                    ) {
                        continue;
                    }
                    // One expansion per Reminder: `reminder_span` may walk the
                    // whole Series, so asking it once and reusing the answer
                    // keeps a long plan from expanding the same Event five times.
                    let span = reminder_span(local, recurrence_id, &display, from, to);
                    if let Some((_, end)) = span
                        && end <= ended_by
                    {
                        continue;
                    }
                    let key = (
                        local.event.uid().to_owned(),
                        reminder.recurrence_id.clone(),
                        reminder.at.as_second(),
                    );
                    found.keep(
                        key,
                        ReminderView {
                            calendar_id: local.calendar.raw(),
                            uid: local.event.uid().to_owned(),
                            recurrence_id: reminder.recurrence_id.clone(),
                            trigger_at: reminder.at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
                            title: reminder.summary,
                            location: local.event.location(recurrence_id),
                            meeting_url: meeting
                                .get_or_insert_with(|| meeting_url(&local.event.to_bytes()))
                                .clone(),
                            start_at: span
                                .map(|(start, _)| start.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()),
                            end_at: span
                                .map(|(_, end)| end.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()),
                        },
                    );
                }
            }
        }
        let mut found = found.found;
        found.sort_by(|a, b| a.trigger_at.cmp(&b.trigger_at).then(a.uid.cmp(&b.uid)));
        Ok(found)
    }

    /// The earliest instant in `[from, to)` at which a Reminder will be
    /// delivered: a Snoozed one resolves to its deadline, anything else to
    /// its trigger. `None` when nothing is due. The planner sleeps until
    /// this, capped at its refresh interval.
    pub fn upcoming(&self, from: Timestamp, to: Timestamp) -> Result<Option<Timestamp>, ApiError> {
        let mut earliest: Option<Timestamp> = None;
        for reminder in self.due_in_ending_by(from, to, from)? {
            let Some(at) = self.delivered_at(&reminder) else {
                continue;
            };
            if at < from || at >= to {
                continue;
            }
            // The instant is only worth waking for if delivery would not
            // already drop it for an ended Event.
            if reminder
                .end_at
                .as_deref()
                .and_then(|end| end.parse::<Timestamp>().ok())
                .is_some_and(|end| end <= at)
            {
                continue;
            }
            earliest = Some(earliest.map_or(at, |earliest| earliest.min(at)));
        }
        Ok(earliest)
    }

    /// The instant `reminder` is delivered: its Snooze deadline when it has
    /// one, else its trigger.
    pub fn delivered_at(&self, reminder: &ReminderView) -> Option<Timestamp> {
        match self.delivered_snooze(reminder) {
            Some(until) => Timestamp::from_second(until).ok(),
            None => reminder.trigger_at.parse().ok(),
        }
    }

    /// The Snooze deadline this source holds for `reminder`, when the plan
    /// delivered a Snooze: settling it may record the Reminder as fired,
    /// unless the user acted again meanwhile.
    pub fn delivered_snooze(&self, reminder: &ReminderView) -> Option<i64> {
        self.delivered_snooze_in(CalendarId::from_raw(reminder.calendar_id), reminder)
    }

    /// Records `reminder` as fired in every Calendar holding its Event,
    /// each settling the Snooze this source read for that copy: one
    /// Reminder was shown for them all, so a copy's own later Snooze (set
    /// before copies were settled together) goes with it rather than
    /// showing a second time. A Snooze or Dismiss recorded after the
    /// snapshot is newer and stays.
    ///
    /// The planner settles before it shows the notification, so a shown
    /// Reminder is always recorded even if tca exits right after (#378); a
    /// show that then fails puts the records back with [`Settled::undo`].
    /// A settle that fails part-way undoes its own records before erring.
    pub fn settle(&self, store: &Store, reminder: &ReminderView) -> Result<Settled, ApiError> {
        let trigger: Timestamp = reminder
            .trigger_at
            .parse()
            .map_err(|err| ApiError::validation(format!("bad trigger instant: {err}")))?;
        let mut settled = Settled {
            uid: reminder.uid.clone(),
            recurrence_id: reminder.recurrence_id.clone().unwrap_or_default(),
            trigger_at: trigger.as_second(),
            replaced: Vec::new(),
        };
        let shown = CalendarId::from_raw(reminder.calendar_id);
        for calendar in store.calendars_holding(&reminder.uid, shown)? {
            match mark_fired_in(
                store,
                calendar,
                &reminder.uid,
                reminder.recurrence_id.as_deref(),
                &reminder.trigger_at,
                self.delivered_snooze_in(calendar, reminder),
            ) {
                Ok(Marked::Fired(replaced)) => settled.replaced.push((calendar, replaced)),
                Ok(Marked::Kept) => {}
                Err(err) => {
                    // Left half-recorded, the Reminder would be held back
                    // without ever having been shown.
                    if let Err(undo_err) = settled.undo(store) {
                        eprintln!(
                            "tca: Reminder {} at {} stays recorded as shown though it never showed: {}",
                            reminder.uid, reminder.trigger_at, undo_err.message
                        );
                    }
                    return Err(err);
                }
            }
        }
        Ok(settled)
    }

    fn delivered_snooze_in(&self, calendar: CalendarId, reminder: &ReminderView) -> Option<i64> {
        let trigger = reminder.trigger_at.parse::<Timestamp>().ok()?.as_second();
        self.actions
            .iter()
            .find(|action| {
                action.calendar == calendar
                    && action.uid == reminder.uid
                    && action.recurrence_id == reminder.recurrence_id.as_deref().unwrap_or("")
                    && action.trigger_at == trigger
                    && action.action == "snooze"
            })?
            .snooze_until
    }
}

/// The Reminder a recorded action names, as its notification showed it.
fn action_view(
    local: &LocalEvent,
    action: &StoredReminderAction,
    span: Option<(Timestamp, Timestamp)>,
) -> ReminderView {
    let instant = |at: Timestamp| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    ReminderView {
        calendar_id: local.calendar.raw(),
        uid: action.uid.clone(),
        recurrence_id: (!action.recurrence_id.is_empty()).then(|| action.recurrence_id.clone()),
        trigger_at: Timestamp::from_second(action.trigger_at)
            .ok()
            .map(instant)
            .unwrap_or_default(),
        title: local
            .event
            .occurrence_summary(&action.recurrence_id)
            .unwrap_or(action.uid.clone()),
        location: local.event.location(action.recurrence_id.as_str()),
        meeting_url: meeting_url(&local.event.to_bytes()),
        start_at: span.map(|(start, _)| instant(start)),
        end_at: span.map(|(_, end)| instant(end)),
    }
}

/// How far back [`recent_reminders`] reaches.
const RECENT_REMINDERS_REACH: SignedDuration = SignedDuration::from_hours(24);

/// The Reminders shown in the [`RECENT_REMINDERS_REACH`] before `now` and not
/// acted on since, newest first, one per Event across Calendars as they
/// were shown: a notification's buttons live only as long as the app that
/// showed it, so these stay reachable from the palette after a restart
/// (#374). One Snoozed or Dismissed through any copy is not listed, nor
/// one whose Calendar is gone or disabled, or that its Event no longer
/// fires (the Occurrence deleted or cancelled, the alarm moved).
pub fn recent_reminders(
    store: &Store,
    now: Timestamp,
    zone_name: &str,
) -> Result<Vec<ReminderView>, ApiError> {
    let display = display_zone(zone_name)?;
    let calendars = store.all_calendars()?;
    let live: HashSet<CalendarId> = calendars
        .iter()
        .filter(|calendar| !calendar.gone && !calendar.disabled)
        .map(|calendar| calendar.id)
        .collect();
    // A copy deleted while the Reminder was acted on through another keeps
    // a stale row, so any copy's action counts: a Dismiss always, a Snooze
    // only while it ends after the showing. A Snooze that has fired again
    // ended at or before it was shown again, and one recorded since the
    // showing ends later.
    let mut dismissed: HashSet<(String, String, i64)> = HashSet::new();
    let mut snoozed: HashMap<(String, String, i64), i64> = HashMap::new();
    for action in store.reminder_actions()? {
        let key = (action.uid, action.recurrence_id, action.trigger_at);
        match (action.action.as_str(), action.snooze_until) {
            ("dismiss", _) => {
                dismissed.insert(key);
            }
            ("snooze", Some(until)) => {
                let latest = snoozed.entry(key).or_insert(until);
                *latest = (*latest).max(until);
            }
            _ => {}
        }
    }
    let mut found = OneCopyEach::new(&calendars);
    for (action, shown_at) in
        store.reminders_fired_since((now - RECENT_REMINDERS_REACH).as_second())?
    {
        let key = (
            action.uid.clone(),
            action.recurrence_id.clone(),
            action.trigger_at,
        );
        if !live.contains(&action.calendar)
            || dismissed.contains(&key)
            || snoozed.get(&key).is_some_and(|&until| until > shown_at)
        {
            continue;
        }
        let Some(local) = store.local_event(action.calendar, &action.uid)? else {
            continue;
        };
        let recurrence_id = action.recurrence_id.as_str();
        if local.event.occurrence_cancelled(recurrence_id) {
            continue;
        }
        let Ok(trigger) = Timestamp::from_second(action.trigger_at) else {
            continue;
        };
        // Planned again at its trigger second: an Occurrence deleted since
        // (an EXDATE leaves the Event stored) no longer fires it. The
        // Calendar's own Reminder counts, and silenced source ones do not.
        let calendar_reminder = calendars
            .iter()
            .find(|calendar| calendar.id == action.calendar)
            .map(|calendar| calendar.reminder_in_effect())
            .unwrap_or_default();
        let fires = local
            .event
            .reminders_with_calendar(
                trigger..trigger + SignedDuration::from_secs(1),
                &display,
                calendar_reminder,
            )
            .iter()
            .any(|planned| planned.recurrence_id.as_deref().unwrap_or("") == recurrence_id);
        if !fires {
            continue;
        }
        let span = reminder_span(&local, recurrence_id, &display, trigger, trigger);
        let key = (
            action.uid.clone(),
            (!recurrence_id.is_empty()).then(|| action.recurrence_id.clone()),
            action.trigger_at,
        );
        found.keep(key, action_view(&local, &action, span));
    }
    Ok(found.found)
}

/// When a Snooze asked for at `now` ends: five minutes later, but never
/// past the start of an Event that has not started yet.
pub fn snooze_deadline(start_at: Option<&str>, now: Timestamp) -> Timestamp {
    let five = now + SignedDuration::from_mins(5);
    match start_at.and_then(|start| start.parse::<Timestamp>().ok()) {
        Some(start) if start > now => five.min(start),
        _ => five,
    }
}

/// Snoozes one Reminder locally until `snooze_until`, in every Calendar
/// holding its Event: the copies are one Reminder.
pub fn snooze_reminder(
    store: &Store,
    calendar_id: i64,
    uid: &str,
    recurrence_id: Option<&str>,
    trigger_at: &str,
    snooze_until: &str,
) -> Result<(), ApiError> {
    let trigger: Timestamp = trigger_at
        .parse()
        .map_err(|err| ApiError::validation(format!("bad trigger instant: {err}")))?;
    let until: Timestamp = snooze_until
        .parse()
        .map_err(|err| ApiError::validation(format!("bad snooze instant: {err}")))?;
    store
        .set_reminder_action_for_copies(
            CalendarId::from_raw(calendar_id),
            uid,
            recurrence_id.unwrap_or_default(),
            trigger.as_second(),
            "snooze",
            Some(until.as_second()),
        )
        .map_err(ApiError::from)
}

/// Records that a Reminder was fired once, so later ticks do not repeat it.
/// `delivered_snooze` is the Snooze deadline the delivering plan read from
/// the store, if it delivered a Snooze: that Snooze is settled. A Snooze or
/// Dismiss recorded since then is a newer decision (a notification button,
/// while a long plan ran unlocked) and is kept.
pub fn mark_reminder_fired(
    store: &Store,
    calendar_id: i64,
    uid: &str,
    recurrence_id: Option<&str>,
    trigger_at: &str,
    delivered_snooze: Option<i64>,
) -> Result<(), ApiError> {
    mark_fired_in(
        store,
        CalendarId::from_raw(calendar_id),
        uid,
        recurrence_id,
        trigger_at,
        delivered_snooze,
    )
    .map(|_| ())
}

/// What [`mark_fired_in`] did to one Calendar's copy.
enum Marked {
    /// A newer Snooze or Dismiss is there and stays.
    Kept,
    /// Recorded as fired, replacing this action, if any.
    Fired(Option<StoredReminderAction>),
}

/// Records one Calendar's copy as fired unless a newer decision is there.
fn mark_fired_in(
    store: &Store,
    calendar: CalendarId,
    uid: &str,
    recurrence_id: Option<&str>,
    trigger_at: &str,
    delivered_snooze: Option<i64>,
) -> Result<Marked, ApiError> {
    let trigger: Timestamp = trigger_at
        .parse()
        .map_err(|err| ApiError::validation(format!("bad trigger instant: {err}")))?;
    let recurrence_id = recurrence_id.unwrap_or_default();
    let before = store.reminder_action(calendar, uid, recurrence_id, trigger.as_second())?;
    if let Some(action) = &before {
        let newer = match action.action.as_str() {
            // A plan never delivers a Dismiss, so a recorded one is newer.
            "dismiss" => true,
            "snooze" => action.snooze_until != delivered_snooze,
            _ => false,
        };
        if newer {
            return Ok(Marked::Kept);
        }
    }
    store.set_reminder_action(
        calendar,
        uid,
        recurrence_id,
        trigger.as_second(),
        "fired",
        None,
    )?;
    Ok(Marked::Fired(before))
}

/// The records one [`ReminderSource::settle`] made, so a notification
/// that then failed to show can be planned again.
#[must_use = "a settle whose show fails must be undone"]
pub struct Settled {
    uid: String,
    recurrence_id: String,
    trigger_at: i64,
    /// Each Calendar settled, with the action its record replaced.
    replaced: Vec<(CalendarId, Option<StoredReminderAction>)>,
}

impl Settled {
    /// Puts back what the settle replaced: no record, or the Snooze it
    /// delivered. A Snooze or Dismiss recorded since the settle is newer
    /// than the failed show and stays. A Calendar that fails does not stop
    /// the rest; the first error is returned.
    pub fn undo(&self, store: &Store) -> Result<(), ApiError> {
        let mut first_err = None;
        for (calendar, before) in &self.replaced {
            if let Err(err) = self.undo_in(store, *calendar, before.as_ref()) {
                first_err.get_or_insert(err);
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    fn undo_in(
        &self,
        store: &Store,
        calendar: CalendarId,
        before: Option<&StoredReminderAction>,
    ) -> Result<(), ApiError> {
        let now =
            store.reminder_action(calendar, &self.uid, &self.recurrence_id, self.trigger_at)?;
        if now.is_none_or(|action| action.action != "fired") {
            return Ok(());
        }
        match before {
            Some(action) => store.set_reminder_action(
                calendar,
                &self.uid,
                &self.recurrence_id,
                self.trigger_at,
                &action.action,
                action.snooze_until,
            )?,
            None => store.clear_reminder_action(
                calendar,
                &self.uid,
                &self.recurrence_id,
                self.trigger_at,
            )?,
        }
        Ok(())
    }
}

/// Dismisses one Reminder locally, in every Calendar holding its Event;
/// the server VALARM stays untouched.
pub fn dismiss_reminder(
    store: &Store,
    calendar_id: i64,
    uid: &str,
    recurrence_id: Option<&str>,
    trigger_at: &str,
) -> Result<(), ApiError> {
    let trigger: Timestamp = trigger_at
        .parse()
        .map_err(|err| ApiError::validation(format!("bad trigger instant: {err}")))?;
    store
        .set_reminder_action_for_copies(
            CalendarId::from_raw(calendar_id),
            uid,
            recurrence_id.unwrap_or_default(),
            trigger.as_second(),
            "dismiss",
            None,
        )
        .map_err(ApiError::from)
}

/// Every Occurrence in the Calendars asked for, from `fromDate` to
/// `toDate` in the Display zone, in time order.
pub fn get_range(store: &Store, query: &RangeQuery) -> Result<RangeView, ApiError> {
    let display = display_zone(&query.display_zone)?;
    let window = range_window(&query.from_date, &query.to_date, &query.display_zone)?;

    let context = Context::of(store)?;
    let events: Vec<LocalEvent> = store
        .local_events_in(window.clone())?
        .into_iter()
        .filter(|local| query.calendar_ids.contains(&local.calendar.raw()))
        .collect();
    // The final sort keeps the answer in time order.
    let mut placed: Vec<(Timestamp, OccurrenceView)> =
        expand_events(&events, &context, &window, &display);
    placed.sort_by_key(|(at, _)| *at);
    let time_entries = if query.include_time_entries {
        Some(time_entries(store, &window)?)
    } else {
        None
    };
    // Absences ride along with the tracking ask (#128) and overlap by
    // plain calendar date: the range's own dates, lexicographically.
    let absences = if query.include_time_entries {
        Some(
            store
                .absences_overlapping(&query.from_date, &query.to_date)?
                .into_iter()
                .map(absence_view)
                .collect(),
        )
    } else {
        None
    };
    Ok(RangeView {
        occurrences: placed.into_iter().map(|(_, view)| view).collect(),
        time_entries,
        absences,
    })
}

/// The Occurrences of `events` overlapping `window`, with the key they sort by.
fn expand_events(
    events: &[LocalEvent],
    context: &Context,
    window: &std::ops::Range<Timestamp>,
    display: &TimeZone,
) -> Vec<(Timestamp, OccurrenceView)> {
    let mut placed = Vec::new();
    for local in events {
        let facts = context.facts(local);
        for one in local.event.placed(window.clone(), display) {
            let at = sort_key(&one, display);
            placed.push((at, view(local, &one, &facts, display)));
        }
    }
    placed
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

/// One Occurrence in detail, wherever it lies in time: for the popover
/// and for a notification clicked outside the visible range.
pub fn get_occurrence(
    store: &Store,
    id: &OccurrenceId,
    display_zone: &str,
) -> Result<OccurrenceDetail, ApiError> {
    let display = self::display_zone(display_zone)?;
    let local = find_event(store, id)?;
    let one = find_placed(&local, id, &display)
        .ok_or_else(|| ApiError::not_found("that Occurrence no longer exists"))?;
    let context = Context::of(store)?;
    let facts = context.facts(&local);
    let me = context.me(local.calendar);
    let written = one
        .recurrence_id
        .as_deref()
        .and_then(|identity| local.event.written_recurrence_id(identity))
        .unwrap_or_default();
    let people = local.event.people(&written);
    let reply_state = facts
        .invitation
        .then(|| {
            reply_state(
                store,
                &local,
                &written,
                &people,
                me,
                context.status_written(local.calendar),
            )
        })
        .transpose()?
        .flatten();
    let reply_supported = facts.invitation
        && context.scheduling(local.calendar)
        && organizer_blocks_scheduling(&people).is_none()
        && people
            .me(me)
            .is_some_and(|party| !asks_client_to_schedule(party));
    // What will actually fire: the Event's own Reminders, or its Read-only
    // Calendar's when it has none or the source's are silenced (#375). A
    // Disabled or Gone Calendar fires nothing, and neither does a cancelled
    // Occurrence or one the user declined.
    let stored = store.calendar(local.calendar)?;
    let declined = people.attendees.iter().any(|attendee| {
        attendee.is_me(me)
            && attendee
                .partstat
                .as_deref()
                .is_some_and(|partstat| partstat.eq_ignore_ascii_case("DECLINED"))
    });
    let active = stored
        .as_ref()
        .is_some_and(|calendar| !calendar.disabled && !calendar.gone)
        && !local.event.occurrence_cancelled(&written)
        && !declined;
    let calendar_reminder = stored
        .map(|calendar| calendar.reminder_in_effect())
        .unwrap_or_default();
    let all_day = matches!(one.occurrence.when, When::AllDay { .. });
    let reminder_plan: Vec<PlannedReminder> = if active {
        local
            .event
            .reminder_plan(&written, all_day, calendar_reminder)
            .into_iter()
            .map(|one| PlannedReminder {
                minutes: one.minutes,
                from_calendar: one.from_calendar,
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(OccurrenceDetail {
        occurrence: view(&local, &one, &facts, &display),
        calendar_name: context
            .calendar_names
            .get(&local.calendar.raw())
            .cloned()
            .unwrap_or_default(),
        location: local
            .event
            .location(&written)
            .filter(|location| !location.is_empty()),
        description: local
            .event
            .description(&written)
            .filter(|description| !description.is_empty()),
        original_zone: one.zone.clone(),
        organizer: people.organizer.as_ref().map(|party| PersonView {
            email: party.email(),
            name: party.name.clone(),
        }),
        attendees: people
            .attendees
            .iter()
            .map(|party| AttendeeView {
                email: party.email(),
                name: party.name.clone(),
                partstat: partstat(party.partstat.as_deref()),
                is_me: party.is_me(me),
            })
            .collect(),
        reply_state,
        reply_supported,
        reminders: local.event.reminder_offsets(&written),
        reminder_plan,
        recurrence: local.event.recurrence_view(),
        meeting_url: meeting_url(&local.event.to_bytes()),
    })
}

/// The fields the popover (or a move) sets. Times are wall clock in the
/// Display zone, `YYYY-MM-DDTHH:MM`, or exact zoned endpoint objects;
/// `null` leaves a field as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventFields {
    /// Another Calendar (same Account): move the whole Event there.
    #[serde(default)]
    pub calendar_id: Option<i64>,
    pub title: Option<String>,
    /// Empty removes the location.
    pub location: Option<String>,
    /// Empty removes the description.
    pub description: Option<String>,
    /// The Event's Categories; empty removes the CATEGORIES property.
    pub categories: Option<Vec<String>>,
    /// The Event's CLASS; `null` leaves it as it is.
    pub class: Option<EventClass>,
    pub start: Option<TimeEdit>,
    pub end: Option<TimeEdit>,
    #[serde(default)]
    pub reminders: Option<Vec<i64>>,
    /// Switches a single Event between timed and All-day; needs both
    /// `start` and `end` in the new kind. A timed Event gets the Display
    /// zone, as a new one does.
    #[serde(default)]
    pub all_day: Option<bool>,
    /// Sets or removes the repeat rule; absent leaves it as it is.
    #[serde(default)]
    pub recurrence: Option<RecurrenceChange>,
}

/// [`create_event`]'s question: a timed Event in one Calendar.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewEvent {
    pub calendar_id: i64,
    pub title: String,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub categories: Option<Vec<String>>,
    /// The Event's CLASS; absent writes none (it reads as Public).
    #[serde(default)]
    pub class: Option<EventClass>,
    #[serde(default)]
    pub all_day: bool,
    /// Wall clock `YYYY-MM-DDTHH:MM`, or DATE `YYYY-MM-DD` when all_day.
    pub start: TimeEdit,
    pub end: TimeEdit,
    #[serde(default)]
    pub reminders: Option<Vec<i64>>,
    /// Makes the new Event repeat; absent creates a one-off.
    #[serde(default)]
    pub recurrence: Option<Recurrence>,
}

/// Creates a timed Event, written in UTC, and queues its push.
pub fn create_event(
    store: &mut Store,
    new: &NewEvent,
    display_zone: &str,
) -> Result<MutationResult, ApiError> {
    let display = self::display_zone(display_zone)?;
    if new.title.trim().is_empty() {
        return Err(ApiError::validation("a title can't be empty"));
    }
    if let Some(problem) = new.recurrence.as_ref().and_then(Recurrence::problem) {
        return Err(ApiError::validation(problem));
    }
    let changes = if new.all_day {
        let start_text = match &new.start {
            TimeEdit::Wall(text) => text,
            TimeEdit::Zoned(_) => {
                return Err(ApiError::validation(
                    "an All-day Event needs DATE endpoints",
                ));
            }
        };
        let end_text = match &new.end {
            TimeEdit::Wall(text) => text,
            TimeEdit::Zoned(_) => {
                return Err(ApiError::validation(
                    "an All-day Event needs DATE endpoints",
                ));
            }
        };
        let parse_date = |text: &str| {
            text.parse::<Date>()
                .ok()
                .filter(|date| date.to_string() == text)
                .ok_or_else(|| ApiError::validation(format!("{text:?} is not a YYYY-MM-DD date")))
        };
        let start = parse_date(start_text)?;
        let end = parse_date(end_text)?;
        if end <= start {
            return Err(ApiError::validation(
                "an All-day Event's end must be after its start",
            ));
        }
        Changes {
            summary: Some(new.title.trim().to_owned()),
            location: new.location.clone(),
            description: new
                .description
                .as_deref()
                .map(|description| description.trim().to_owned()),
            categories: categories_of(new.categories.as_deref())?,
            class: new.class,
            times: None,
            reminders: new.reminders.clone(),
            recurrence: new
                .recurrence
                .clone()
                .map(|rule| RecurrenceChange::Set { rule }),
            ..Changes::default()
        }
    } else {
        changes_of(
            &EventFields {
                calendar_id: None,
                title: Some(new.title.clone()),
                location: new.location.clone(),
                description: new.description.clone(),
                categories: new.categories.clone(),
                class: new.class,
                start: Some(new.start.clone()),
                end: Some(new.end.clone()),
                reminders: new.reminders.clone(),
                all_day: None,
                recurrence: new
                    .recurrence
                    .clone()
                    .map(|rule| RecurrenceChange::Set { rule }),
            },
            &display,
            false,
        )?
    };
    // The repeat's end is a date on the Event's own clock: refused here,
    // as validation, before composing (the seam refuses it too, but that
    // error would read as internal).
    if let Some(RecurrenceEnd::Until { date }) = new.recurrence.as_ref().map(|rule| &rule.end) {
        let start_day = if new.all_day {
            match &new.start {
                TimeEdit::Wall(text) => Some(text.clone()),
                TimeEdit::Zoned(_) => None,
            }
        } else {
            changes
                .times
                .and_then(|(start, _)| Timestamp::from_second(start).ok())
                .map(|at| at.to_zoned_datetime(display.clone()).date().to_string())
        };
        if start_day.is_some_and(|start_day| *date < start_day) {
            return Err(ApiError::validation(
                "the repeat can't end before it starts",
            ));
        }
    }
    let calendar = store
        .all_calendars()?
        .into_iter()
        .find(|calendar| calendar.id.raw() == new.calendar_id)
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    writable(&calendar)?;
    let name = fresh_name();
    let uid = format!("{name}@tca");
    let href = format!("{}/{name}.ics", calendar.href.trim_end_matches('/'));
    let raw = if new.all_day {
        let start = match &new.start {
            TimeEdit::Wall(text) => text.as_str(),
            TimeEdit::Zoned(_) => unreachable!("all-day endpoints validated above"),
        };
        let end = match &new.end {
            TimeEdit::Wall(text) => text.as_str(),
            TimeEdit::Zoned(_) => unreachable!("all-day endpoints validated above"),
        };
        EventResource::compose_all_day(&uid, Timestamp::now().as_second(), &changes, start, end)
    } else {
        EventResource::compose(&uid, Timestamp::now().as_second(), &changes, display_zone)
    }
    .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?;
    let context = Context::of(store)?;
    pending::queue_create(store, calendar.id, &href, &raw).map_err(pending_error)?;
    let id = OccurrenceId {
        calendar_id: new.calendar_id,
        uid,
        recurrence_id: None,
    };
    // A repeating Event's Occurrences are addressed by identity, which the
    // single-Occurrence lookup does not know: return the window instead.
    let upserted = if changes.recurrence.is_some() {
        find_event(store, &id)
            .map(|local| {
                let around = local.event.times().map(|(start, _)| start).unwrap_or(0);
                upserted_window(&context, &local, &display, around)
            })
            .unwrap_or_default()
    } else {
        upserted(store, &context, &id, &display)
    };
    Ok(MutationResult {
        upserted,
        removed: vec![],
    })
}

/// Reads an `.ics` file and answers what it would import, writing nothing:
/// each Event's identity, title, kind and first Occurrence, and why anything
/// else is left out.
pub fn preview_ics_import(content: &[u8], display_zone: &str) -> Result<ImportPreview, ApiError> {
    let display = self::display_zone(display_zone)?;
    let import = crate::ical::import_calendar(content)
        .map_err(|err| ApiError::validation(err.to_string()))?;
    let text = |at: i64, all_day: bool, floating: bool| -> Result<String, ApiError> {
        let timestamp = Timestamp::from_second(at)
            .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?;
        Ok(if all_day {
            TimeZone::UTC.to_datetime(timestamp).date().to_string()
        } else if floating {
            // Floating times are the written wall clock, meant for the
            // Display zone; the crate carries them on the UTC clock.
            TimeZone::UTC
                .to_datetime(timestamp)
                .strftime("%Y-%m-%dT%H:%M")
                .to_string()
        } else {
            timestamp
                .to_zoned_datetime(display.clone())
                .strftime("%Y-%m-%dT%H:%M")
                .to_string()
        })
    };
    Ok(ImportPreview {
        events: import
            .events
            .iter()
            .map(|event| {
                let mut shown = ImportPreviewEvent {
                    uid: event.uid().to_owned(),
                    summary: event.summary().unwrap_or_default(),
                    all_day: false,
                    series: event.is_series(),
                    start: String::new(),
                    end: String::new(),
                };
                // The first Occurrence, as the week would place it: dates for
                // an All-day one, the Display zone's wall clock otherwise.
                match event.first_occurrence(&display) {
                    Some(When::AllDay { start, end }) => {
                        shown.all_day = true;
                        shown.start = start.to_string();
                        shown.end = end.to_string();
                    }
                    Some(When::Timed { start, end }) => {
                        shown.start = text(start.as_second(), false, false)?;
                        shown.end = text(end.as_second(), false, false)?;
                    }
                    // Nothing occurs near DTSTART: its own span stands in.
                    None => {
                        let (start, end) = event.times().ok_or_else(|| {
                            ApiError::new(ErrorKind::Internal, "an imported Event has no times")
                        })?;
                        shown.all_day = event.is_all_day();
                        shown.start = text(start, shown.all_day, event.is_floating())?;
                        shown.end = text(end, shown.all_day, event.is_floating())?;
                    }
                }
                Ok(shown)
            })
            .collect::<Result<_, ApiError>>()?,
        skipped: import.skipped.into_iter().map(skipped_view).collect(),
    })
}

/// Imports an `.ics` file's Events into one Calendar, each as an ordinary
/// Pending Create that keeps its UID, and answers what was queued and what
/// was left out. The bytes are read again: a preview is never trusted state.
/// An Event whose UID is already live in the Calendar is skipped, not
/// duplicated.
pub fn import_ics(
    store: &mut Store,
    calendar_id: i64,
    content: &[u8],
    display_zone: &str,
) -> Result<ImportReport, ApiError> {
    // The file's own times are kept as written: the Display zone only
    // formats a preview, so here it is validated and nothing more.
    self::display_zone(display_zone)?;
    let import = crate::ical::import_calendar(content)
        .map_err(|err| ApiError::validation(err.to_string()))?;
    let calendar = store
        .calendar(CalendarId::from_raw(calendar_id))?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    writable(&calendar)?;
    let mut report = ImportReport {
        imported: Vec::new(),
        skipped: import.skipped.into_iter().map(skipped_view).collect(),
    };
    let mut remaining = import.events.into_iter();
    while let Some(event) = remaining.next() {
        let uid = event.uid().to_owned();
        let summary = event.summary().unwrap_or_default();
        let queued = (|| -> Result<Option<String>, ApiError> {
            if store.local_event(calendar.id, &uid)?.is_some() {
                return Ok(None);
            }
            let href = free_href_in(store, calendar.id, &fresh_name())?;
            pending::queue_create(store, calendar.id, &href, &event.to_bytes())
                .map_err(pending_error)?;
            Ok(Some(href))
        })();
        match queued {
            Ok(Some(href)) => report.imported.push(ImportedEvent { uid, summary, href }),
            Ok(None) => report.skipped.push(ImportSkipped {
                summary: Some(summary),
                reason: "already in this Calendar".into(),
            }),
            Err(err) => {
                // What was queued stays queued and syncs. Nothing more is
                // written, and every Event left out is named, not dropped.
                let reason = format!("the import stopped: {}", err.message);
                report.skipped.push(ImportSkipped {
                    summary: Some(summary),
                    reason: reason.clone(),
                });
                report
                    .skipped
                    .extend(remaining.by_ref().map(|event| ImportSkipped {
                        summary: Some(event.summary().unwrap_or_default()),
                        reason: reason.clone(),
                    }));
                break;
            }
        }
    }
    Ok(report)
}

fn skipped_view(skip: crate::ical::ImportSkip) -> ImportSkipped {
    ImportSkipped {
        summary: skip.summary,
        reason: skip.reason,
    }
}

/// Changes an Event's title, location or times, at the asked scope
/// (decision #8): "this one" an Override, "this and following" a Split,
/// "all" the Primary (with its Overrides and EXDATEs following the rules
/// in `ical`). A different `calendarId` moves the whole Event to that
/// Calendar (same Account), as the same change.
pub fn update_event(
    store: &mut Store,
    id: &OccurrenceId,
    fields: &EventFields,
    scope: Scope,
    display_zone: &str,
) -> Result<MutationResult, ApiError> {
    let display = self::display_zone(display_zone)?;
    let moving_to = fields
        .calendar_id
        .filter(|calendar_id| *calendar_id != id.calendar_id);
    if moving_to.is_some() && scope != Scope::All {
        return Err(ApiError::validation(
            "moving to another Calendar moves the whole Event, all its Occurrences",
        ));
    }
    if fields.title.is_none()
        && fields.location.is_none()
        && fields.description.is_none()
        && fields.categories.is_none()
        && fields.class.is_none()
        && fields.start.is_none()
        && fields.end.is_none()
        && fields.reminders.is_none()
        && fields.all_day.is_none()
        && fields.recurrence.is_none()
        && moving_to.is_none()
    {
        return Err(ApiError::validation("the edit changes nothing"));
    }
    if let Some(change) = &fields.recurrence {
        // A rule belongs to the Series, never to one Occurrence: there is
        // no "this one" to write it on.
        if scope == Scope::ThisOne {
            return Err(ApiError::validation(
                EditError::RecurrenceOnOccurrence.to_string(),
            ));
        }
        if let RecurrenceChange::Set { rule } = change
            && let Some(problem) = rule.problem()
        {
            return Err(ApiError::validation(problem));
        }
    }
    let reminder_only = fields.title.is_none()
        && fields.location.is_none()
        && fields.description.is_none()
        && fields.categories.is_none()
        && fields.class.is_none()
        && fields.start.is_none()
        && fields.end.is_none()
        && fields.calendar_id.is_none()
        && fields.all_day.is_none()
        && fields.recurrence.is_none()
        && fields.reminders.is_some();
    let context = Context::of(store)?;
    let local = editable(
        store,
        &context,
        id,
        scope,
        if reminder_only {
            Write::Reminders
        } else {
            Write::Fields
        },
    )?;
    // A Calendar move is whole-Event: its scope is never narrowed.
    let scope = if moving_to.is_none() {
        card_scope(&local, id, scope, context.is_invitation(&local))
    } else {
        scope
    };
    let was_all_day = local.event.is_all_day();
    let all_day = fields.all_day.unwrap_or(was_all_day);
    let switching = all_day != was_all_day;
    if switching {
        if local.event.is_series() {
            return Err(ApiError::validation(
                EditError::SeriesKindChange.to_string(),
            ));
        }
        if fields.start.is_none() || fields.end.is_none() {
            return Err(ApiError::validation(
                "switching between timed and All-day needs a new start and end",
            ));
        }
    }
    // Floating time belongs to no zone: the wall clock told is the one
    // written, whichever zone the user is in (the seam reads a floating
    // value as that wall clock on UTC). An Event switched to timed gets
    // the Display zone, as a new one does.
    let clock = if all_day || (!switching && local.event.is_floating()) {
        TimeZone::UTC
    } else {
        display.clone()
    };
    let mut changes = changes_of(fields, &clock, all_day)?;
    if switching {
        changes.kind = Some(if all_day {
            Kind::AllDay
        } else {
            Kind::Timed(display.iana_name().map(str::to_owned).ok_or_else(|| {
                ApiError::validation("the Display zone has no IANA name to write")
            })?)
        });
    }
    if moving_to.is_none() && changes == Changes::default() {
        return Err(ApiError::validation("the edit changes nothing"));
    }
    // A time sent back as it shows keeps the instant it has: in a
    // fall-back's repeated hour the wall clock alone names the first pass,
    // and resizing only the end must not move the start. Which "was"
    // depends on the scope: the Primary's for "all" (an Occurrence's told
    // times converted by the same shift), the Occurrence's own for the
    // other two.
    let occurrence_times =
        find_placed(&local, id, &clock).and_then(|placed| match placed.occurrence.when {
            When::Timed { start, end } => Some((start.as_second(), end.as_second())),
            When::AllDay { start, end } => Some((
                start
                    .to_zoned_datetime(TimeZone::UTC)
                    .ok()?
                    .timestamp()
                    .as_second(),
                end.to_zoned_datetime(TimeZone::UTC)
                    .ok()?
                    .timestamp()
                    .as_second(),
            )),
        });
    // A switch of kind writes the told times as they are: the old ones
    // are of the other kind, so there is no instant to keep.
    if let Some((start, end)) = changes.times.filter(|_| !switching) {
        match scope {
            Scope::All if local.event.is_series() && id.recurrence_id.is_some() => {
                let was = occurrence_times.ok_or_else(|| {
                    ApiError::validation("that Occurrence's times can't be rewritten")
                })?;
                let (primary_start, primary_end) = local.event.times().ok_or_else(|| {
                    ApiError::validation("that Occurrence's times can't be rewritten")
                })?;
                let (start, end) = adjusted_times(fields, (start, end), was, &clock)?;
                // The selected occurrence's duration change — not
                // its duration — applies to the Primary: dragging a
                // shorter Override must not shrink every ordinary
                // occurrence, and must never invert the Primary.
                let derived_end = primary_end + (start - was.0) + ((end - start) - (was.1 - was.0));
                let derived_start = primary_start + (start - was.0);
                if derived_end <= derived_start {
                    return Err(ApiError::validation(
                        "that resize would invert the Series itself",
                    ));
                }
                changes.times = Some((derived_start, derived_end));
            }
            Scope::All => {
                if let Some(was) = local.event.times() {
                    changes.times = Some(adjusted_times(fields, (start, end), was, &clock)?);
                }
            }
            Scope::ThisOne | Scope::ThisAndFollowing => {
                if let Some(was) = occurrence_times {
                    changes.times = Some(adjusted_times(fields, (start, end), was, &clock)?);
                }
            }
        }
    }
    // Tried on a copy first: an edit that can't apply is refused before
    // anything is queued. A move skips this: move_event applies the
    // edit once, to the bytes it queues.
    let recurrence_id = id.recurrence_id.clone().unwrap_or_default();
    if moving_to.is_none() {
        match scope {
            Scope::All => local
                .event
                .clone()
                .try_apply(&Edit::Update(changes.clone()))
                .map_err(|err| ApiError::validation(err.to_string()))?,
            Scope::ThisOne => local
                .event
                .clone()
                .try_apply(&Edit::Occurrence {
                    recurrence_id: recurrence_id.clone(),
                    changes: changes.clone(),
                })
                .map_err(|err| ApiError::validation(err.to_string()))?,
            Scope::ThisAndFollowing => {
                let probe = local.event.clone();
                let tail = probe
                    .split_tail(&recurrence_id, &format!("{}@tca", fresh_name()))
                    .map_err(|err| ApiError::validation(err.to_string()))?;
                if changes != Changes::default() {
                    let mut tail = crate::ical::EventResource::parse(&tail)
                        .map_err(|err| ApiError::validation(err.to_string()))?;
                    // The same tail edit queueing makes, so an extra-date cut
                    // is reanchored here exactly as it will be there.
                    probe
                        .retime_tail(&mut tail, &recurrence_id, &changes)
                        .map_err(|err| ApiError::validation(err.to_string()))?;
                }
            }
        }
    }
    // Every fallible read before the write: once the intent is queued,
    // the caller must get its change id back.
    if let Some(target_calendar_id) = moving_to {
        let around = occurrence_times
            .map(|(start, _)| start)
            .or_else(|| local.event.times().map(|(start, _)| start))
            .unwrap_or(0);
        return move_event(
            store,
            &context,
            &local,
            id,
            target_calendar_id,
            &changes,
            &display,
            around,
        );
    }
    let around = occurrence_times
        .map(|(start, _)| start)
        .or_else(|| local.event.times().map(|(start, _)| start))
        .unwrap_or(0);
    let target = whole(&local);
    let mut tail: Option<(String, String)> = None;
    match scope {
        Scope::All => pending::queue_edit(store, &target, changes),
        Scope::ThisOne => pending::queue_override(store, &target, &recurrence_id, changes),
        Scope::ThisAndFollowing => {
            let tail_href = tail_href_for(store, &local)?;
            let uid = format!("{}@tca", fresh_name());
            let queued = pending::queue_split(
                store,
                &target,
                &recurrence_id,
                &uid,
                &tail_href,
                Some(changes),
            );
            if queued.is_ok() {
                tail = Some((tail_href, uid));
            }
            queued
        }
    }
    .map_err(pending_error)?;
    // The optimistic delta: after a Series shift or a Split the old
    // Occurrence identities are gone, so the whole old Series leaves
    // and the resulting Occurrences come back as replacements (the
    // announced range reload has the last word either way).
    let whole_id = OccurrenceId {
        calendar_id: id.calendar_id,
        uid: id.uid.clone(),
        recurrence_id: None,
    };
    let (removed, upserted) = match scope {
        Scope::ThisAndFollowing => {
            let mut views = find_event(store, id)
                .map(|head| upserted_window(&context, &head, &display, around))
                .unwrap_or_default();
            if let Some((_, tail_uid)) = &tail
                && let Ok(tail_local) = find_event(
                    store,
                    &OccurrenceId {
                        calendar_id: id.calendar_id,
                        uid: tail_uid.clone(),
                        recurrence_id: None,
                    },
                )
            {
                views.extend(upserted_window(&context, &tail_local, &display, around));
            }
            (vec![whole_id], views)
        }
        // A repeat change moves the Series' identities (or makes one), as an
        // "all" time shift does: the whole old Series leaves and the new
        // window comes back.
        Scope::All
            if fields.recurrence.is_some()
                || (local.event.is_series() && id.recurrence_id.is_some()) =>
        {
            (
                vec![whole_id],
                find_event(store, id)
                    .map(|fresh| upserted_window(&context, &fresh, &display, around))
                    .unwrap_or_default(),
            )
        }
        _ => (vec![], upserted(store, &context, id, &display)),
    };
    Ok(MutationResult { upserted, removed })
}

/// The Occurrence `id` names as it now is, if it still shows.
fn upserted(
    store: &Store,
    context: &Context,
    id: &OccurrenceId,
    display: &TimeZone,
) -> Vec<OccurrenceView> {
    let Ok(local) = find_event(store, id) else {
        return vec![];
    };
    let facts = context.facts(&local);
    find_placed(&local, id, display)
        .map(|one| view(&local, &one, &facts, display))
        .into_iter()
        .collect()
}

/// The told start/end with any time shown as it was kept at its instant
/// (see `shown_as`), refused where the end reads before the start.
fn adjusted_times(
    fields: &EventFields,
    told: (i64, i64),
    was: (i64, i64),
    clock: &TimeZone,
) -> Result<(i64, i64), ApiError> {
    let start = if shown_as(&fields.start, was.0, clock) {
        was.0
    } else {
        told.0
    };
    let end = if shown_as(&fields.end, was.1, clock) {
        was.1
    } else {
        told.1
    };
    if end <= start {
        return Err(ApiError::validation("an Event must end after it starts"));
    }
    Ok((start, end))
}

/// Every Occurrence of `local` from the week containing `around` (an
/// instant) onward about a year, as replacement views: the optimistic delta for a Series
/// mutation whose Occurrence identities moved (an "all" shift, a
/// Split, a Calendar move) — the range reload still has the last word.
fn upserted_window(
    context: &Context,
    local: &LocalEvent,
    display: &TimeZone,
    around: i64,
) -> Vec<OccurrenceView> {
    let (Ok(from), Ok(to)) = (
        Timestamp::from_second(around.saturating_sub(8 * 86_400)),
        Timestamp::from_second(around.saturating_add(370 * 86_400)),
    ) else {
        return vec![];
    };
    let facts = context.facts(local);
    local
        .event
        .placed(from..to, display)
        .iter()
        .map(|one| view(local, one, &facts, display))
        .collect()
}

/// Whether `told` is the wall clock `was` shows on `clock`.
fn shown_as(told: &Option<TimeEdit>, was: i64, clock: &TimeZone) -> bool {
    match told {
        Some(TimeEdit::Zoned(exact)) => exact
            .instant_utc
            .parse::<Timestamp>()
            .is_ok_and(|at| at.as_second() == was),
        Some(TimeEdit::Wall(text)) => {
            let shown = Timestamp::from_second(was).ok().map(|at| {
                at.to_zoned_datetime(clock.clone())
                    .strftime("%Y-%m-%dT%H:%M")
                    .to_string()
            });
            Some(text.as_str()) == shown.as_deref()
        }
        None => false,
    }
}

/// The href a fresh Series tail gets in `local`'s Calendar: the Event's
/// own name with a counter until it is free, as a create's would be.
fn tail_href_for(store: &Store, local: &LocalEvent) -> Result<String, ApiError> {
    let calendar = store
        .calendar(local.calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    let base = local
        .href
        .rsplit('/')
        .next()
        .unwrap_or("event")
        .trim_end_matches(".ics");
    for n in 1..1000 {
        let name = if n == 1 {
            format!("{base}-2")
        } else {
            format!("{base}-{n}")
        };
        let href = format!("{}/{name}.ics", calendar.href.trim_end_matches('/'));
        if store.server_copy(local.calendar, &href)?.is_none() {
            return Ok(href);
        }
    }
    Err(ApiError::validation(
        "no free name for the new Series in this Calendar",
    ))
}

/// A free href for an Event named `base` in `calendar`: `base.ics` when
/// nothing holds it, else `base-2.ics`, `base-3.ics`, … as a create's
/// would be. A tombstone counts as held: a Pending change still owns it
/// until it settles.
fn free_href_in(store: &Store, calendar: CalendarId, base: &str) -> Result<String, ApiError> {
    let calendar = store
        .calendar(calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    for n in 1..1000 {
        let name = if n == 1 {
            base.to_owned()
        } else {
            format!("{base}-{n}")
        };
        let href = format!("{}/{name}.ics", calendar.href.trim_end_matches('/'));
        if store.server_copy(calendar.id, &href)?.is_none() {
            return Ok(href);
        }
    }
    Err(ApiError::validation(
        "no free name for the Event in this Calendar",
    ))
}

/// Moves the whole Event `local` (with `changes` applied) to another
/// Calendar of the same Account and queues the move as one change.
#[allow(clippy::too_many_arguments)]
fn move_event(
    store: &mut Store,
    context: &Context,
    local: &LocalEvent,
    id: &OccurrenceId,
    target_calendar_id: i64,
    changes: &Changes,
    display: &TimeZone,
    around: i64,
) -> Result<MutationResult, ApiError> {
    let target_calendar = CalendarId::from_raw(target_calendar_id);
    let target = store
        .calendar(target_calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    writable(&target)?;
    let source = store
        .calendar(local.calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    if target.account != source.account {
        return Err(ApiError::validation(
            "moving to another Calendar works within the same Account",
        ));
    }
    let file = local.href.rsplit('/').next().unwrap_or("event.ics");
    let base = file.trim_end_matches(".ics");
    let preferred_href = format!("{}/{}", target.href.trim_end_matches('/'), file);
    let target_href = match store.server_copy(target_calendar, &preferred_href)? {
        None => preferred_href,
        // A tombstone is not a live Event: an earlier move (moving back)
        // or delete still owns that href until it settles, so take the
        // next free name instead of refusing the move.
        Some(copy) if copy.deleted => free_href_in(store, target_calendar, base)?,
        Some(_) => {
            return Err(ApiError::validation(
                "that Calendar already has an Event with this name",
            ));
        }
    };
    if store.local_event(target_calendar, &id.uid)?.is_some() {
        return Err(ApiError::validation("that Calendar already has this Event"));
    }
    let pre_raw = local.event.to_bytes();
    let mut moved = local.event.clone();
    moved
        .try_apply(&Edit::Update(changes.clone()))
        .map_err(|err| ApiError::validation(err.to_string()))?;
    pending::queue_move(
        store,
        &whole(local),
        target_calendar,
        &target_href,
        &moved.to_bytes(),
        &pre_raw,
        Some(changes.clone()),
    )
    .map_err(pending_error)?;
    let target_id = OccurrenceId {
        calendar_id: target_calendar_id,
        uid: id.uid.clone(),
        recurrence_id: None,
    };
    // A moved Series' Occurrences have no single-occurrence lookup in
    // the target (their identities need the recurrence ID): return the
    // moved Series' replacements around the Occurrence that was edited.
    let views = find_event(store, &target_id)
        .map(|fresh| upserted_window(context, &fresh, display, around))
        .unwrap_or_default();
    Ok(MutationResult {
        upserted: views,
        removed: vec![OccurrenceId {
            calendar_id: id.calendar_id,
            uid: id.uid.clone(),
            recurrence_id: None,
        }],
    })
}

/// Validates an Event's Categories as written: trimmed, empty names
/// dropped, control characters refused (the UI edits them on one line),
/// and case-insensitive duplicates collapsed to their first spelling.
fn categories_of(categories: Option<&[String]>) -> Result<Option<Vec<String>>, ApiError> {
    let Some(categories) = categories else {
        return Ok(None);
    };
    let mut found: Vec<String> = Vec::new();
    for category in categories {
        let category = category.trim();
        if category.is_empty() {
            continue;
        }
        if category.chars().any(char::is_control) {
            return Err(ApiError::validation(
                "a Category can't contain control characters",
            ));
        }
        if !found.iter().any(|seen| seen.eq_ignore_ascii_case(category)) {
            found.push(category.to_owned());
        }
    }
    Ok(Some(found))
}

/// Reads [`EventFields`] into the seam's [`Changes`], validating them;
/// wall times are read on `clock`.
fn changes_of(fields: &EventFields, clock: &TimeZone, all_day: bool) -> Result<Changes, ApiError> {
    let summary = match fields.title.as_deref().map(str::trim) {
        Some("") => return Err(ApiError::validation("a title can't be empty")),
        title => title.map(str::to_owned),
    };
    let instant = |edit: &TimeEdit| {
        if all_day {
            return match edit {
                TimeEdit::Wall(text) => text
                    .parse::<Date>()
                    .ok()
                    .filter(|date| date.to_string() == *text)
                    .and_then(|date| date.to_zoned_datetime(TimeZone::UTC).ok())
                    .map(|zoned| zoned.timestamp().as_second()),
                TimeEdit::Zoned(_) => None,
            }
            .ok_or_else(|| ApiError::validation("an All-day Event needs DATE endpoints"));
        }
        match edit {
            TimeEdit::Zoned(exact) => exact
                .instant_utc
                .parse::<Timestamp>()
                .map(|at| at.as_second())
                .map_err(|_| {
                    ApiError::validation(format!(
                        "{:?} is not an RFC 3339 instant",
                        exact.instant_utc
                    ))
                }),
            TimeEdit::Wall(text) => text
                .parse::<jiff::civil::DateTime>()
                .ok()
                .and_then(|civil| civil.to_zoned_datetime(clock.clone()).ok())
                .map(|zoned| zoned.timestamp().as_second())
                .ok_or_else(|| {
                    ApiError::validation(format!("{text:?} is not a YYYY-MM-DDTHH:MM time"))
                }),
        }
    };
    let times = match (fields.start.as_ref(), fields.end.as_ref()) {
        (None, None) => None,
        (Some(start), Some(end)) => {
            let (start, end) = (instant(start)?, instant(end)?);
            if end <= start {
                return Err(ApiError::validation("an Event must end after it starts"));
            }
            Some((start, end))
        }
        _ => {
            return Err(ApiError::validation(
                "a start needs an end, and an end a start",
            ));
        }
    };
    Ok(Changes {
        summary,
        location: fields
            .location
            .as_deref()
            .map(|location| location.trim().to_owned()),
        description: fields
            .description
            .as_deref()
            .map(|description| description.trim().to_owned()),
        categories: categories_of(fields.categories.as_deref())?,
        class: fields.class,
        times,
        reminders: fields.reminders.clone(),
        all_day: all_day && times.is_some(),
        kind: None,
        recurrence: fields.recurrence.clone(),
    })
}

/// A name no other Event has: the time and a per-process random key.
fn fresh_name() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(COUNT.fetch_add(1, Ordering::Relaxed));
    hasher.write_i128(Timestamp::now().as_nanosecond());
    format!(
        "{:x}-{:016x}",
        Timestamp::now().as_millisecond(),
        hasher.finish()
    )
}

/// Deletes at the asked scope (decision #8): "this one" excludes the
/// Occurrence (its Override goes), "this and following" ends the Series
/// before it, "all" deletes the Event whole.
pub fn delete_event(
    store: &mut Store,
    id: &OccurrenceId,
    scope: Scope,
    display_zone: &str,
) -> Result<MutationResult, ApiError> {
    let display = self::display_zone(display_zone)?;
    let context = Context::of(store)?;
    let local = editable(store, &context, id, scope, Write::Delete)?;
    let invitation = context.is_invitation(&local);
    if invitation && scope != Scope::All {
        // An Invitation is the organizer's Series: deleting part of it
        // would rewrite their Event, so the whole resource goes.
        return Err(ApiError::validation(
            "an Invitation is deleted whole, not by Occurrence",
        ));
    }
    // A retained Override is deleted as its own component, never as the
    // former Primary beside it.
    let scope = card_scope(&local, id, scope, invitation);
    let around = find_placed(&local, id, &display)
        .and_then(|placed| match placed.occurrence.when {
            When::Timed { start, .. } => Some(start.as_second()),
            When::AllDay { .. } => None,
        })
        .or_else(|| local.event.times().map(|(start, _)| start))
        .unwrap_or(0);
    let target = whole(&local);
    match scope {
        Scope::All => pending::queue_delete(store, &target, invitation).map_err(pending_error)?,
        Scope::ThisOne => {
            let recurrence_id = id.recurrence_id.clone().unwrap_or_default();
            Some(pending::queue_exclude(store, &target, &recurrence_id).map_err(pending_error)?)
        }
        Scope::ThisAndFollowing => {
            let recurrence_id = id.recurrence_id.clone().unwrap_or_default();
            Some(pending::queue_truncate(store, &target, &recurrence_id).map_err(pending_error)?)
        }
    };
    // A suffix delete's surviving head comes back as replacements, so
    // earlier Occurrences don't depend on the reload to reappear.
    let upserted = match scope {
        Scope::ThisAndFollowing => find_event(store, id)
            .map(|fresh| upserted_window(&context, &fresh, &display, around))
            .unwrap_or_default(),
        _ => vec![],
    };
    Ok(MutationResult {
        upserted,
        // A suffix delete takes every later Occurrence with it, so the
        // whole Series leaves the delta (identities after the cut are
        // gone, not just the cut's).
        removed: vec![OccurrenceId {
            calendar_id: id.calendar_id,
            uid: id.uid.clone(),
            recurrence_id: match scope {
                Scope::All | Scope::ThisAndFollowing => None,
                Scope::ThisOne => id.recurrence_id.clone(),
            },
        }],
    })
}

/// Answers an Invitation (decision #9): queues a Reply that changes only the
/// user's own attendee line. "This one" answers an Occurrence (its Override,
/// made if it has none); "all" answers the Series as a whole, leaving
/// Overrides that carry their own answer alone. The server delivers it.
pub fn reply_event(
    store: &mut Store,
    id: &OccurrenceId,
    partstat: Partstat,
    scope: Scope,
    display_zone: &str,
) -> Result<MutationResult, ApiError> {
    let display = self::display_zone(display_zone)?;
    if scope == Scope::ThisAndFollowing {
        return Err(ApiError::validation(
            "a Reply is to one Occurrence or to all of them",
        ));
    }
    let answer = match partstat {
        Partstat::Accepted => "ACCEPTED",
        Partstat::Tentative => "TENTATIVE",
        Partstat::Declined => "DECLINED",
        _ => {
            return Err(ApiError::validation(
                "a Reply is accepted, tentative or declined",
            ));
        }
    };
    let context = Context::of(store)?;
    let local = editable(store, &context, id, scope, Write::Reply)?;
    let me = context.me(local.calendar);
    // The component this answer belongs on: "all" answers the Primary, "this
    // one" the Occurrence's Override (its lines as the resource writes them).
    let written = match scope {
        Scope::All => String::new(),
        _ => id
            .recurrence_id
            .as_deref()
            .and_then(|identity| local.event.written_recurrence_id(identity))
            .unwrap_or_default(),
    };
    let people = local.event.people(&written);
    let mine = people
        .attendees
        .iter()
        .find(|party| party.is_me(me))
        .ok_or_else(|| {
            ApiError::new(
                ErrorKind::ReadOnly,
                "tca can't tell which attendee you are in this Account; \
             sync it or give it an email address",
            )
        })?;
    if asks_client_to_schedule(mine) {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            "this Invitation asks the calendar client to send its Reply, which tca doesn't do",
        ));
    }
    if let Some(reason) = organizer_blocks_scheduling(&people) {
        return Err(ApiError::new(ErrorKind::ReadOnly, reason));
    }
    if !context.scheduling(local.calendar) {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            "this server has no CalDAV scheduling, so a Reply couldn't reach the organizer",
        ));
    }
    let attendee = mine.address.clone();
    let uid = local.event.uid().to_owned();
    let target = Target {
        calendar: local.calendar,
        href: local.href.clone(),
        recurrence_id: match scope {
            Scope::All => String::new(),
            _ => written.clone(),
        },
    };
    // Tried on a copy first: an answer that can't apply is refused before
    // anything is queued.
    local
        .event
        .clone()
        .try_apply(&Edit::SetPartstat {
            attendee: attendee.clone(),
            partstat: answer.into(),
            recurrence_id: target.recurrence_id.clone(),
            resend: false,
            uid: uid.clone(),
        })
        .map_err(|err| ApiError::validation(err.to_string()))?;
    pending::queue_reply(store, &target, &uid, &attendee, answer).map_err(pending_error)?;
    Ok(MutationResult {
        upserted: upserted(store, &context, id, &display),
        removed: vec![],
    })
}

/// Re-sends the answer to an Invitation after a failure: the waiting Reply
/// exactly (its own target and PARTSTAT, a Conflict included), else the
/// stored answer re-PUT from the component that carries it.
pub fn retry_reply(
    store: &mut Store,
    id: &OccurrenceId,
    display_zone: &str,
) -> Result<MutationResult, ApiError> {
    let display = self::display_zone(display_zone)?;
    let context = Context::of(store)?;
    let local = editable(store, &context, id, Scope::All, Write::Reply)?;
    let me = context.me(local.calendar);
    let written = id
        .recurrence_id
        .as_deref()
        .and_then(|identity| local.event.written_recurrence_id(identity))
        .unwrap_or_default();
    // A waiting Reply keeps its exact target and answer, so retrying a
    // whole-Series answer never turns it into an Occurrence one.
    if let Some(change) = store.pending_changes()?.into_iter().rev().find(|change| {
        change.kind == "reply"
            && change.target.calendar == local.calendar
            && change.target.href == local.href
            && (change.target.recurrence_id.is_empty()
                || change
                    .target
                    .recurrence_id
                    .trim()
                    .eq_ignore_ascii_case(written.trim()))
            && change.state != ChangeState::Reverted
    }) && let Some(crate::intent::Intent::Edit(Edit::SetPartstat {
        uid,
        attendee,
        partstat,
        ..
    })) = crate::intent::Intent::from_stored(&change.kind, &change.intent)
    {
        // The waiting answer is only re-sent if it may still be delivered:
        // the attendee is still there and asks the server to schedule.
        let people = local.event.people(&change.target.recurrence_id);
        let mine = people
            .attendees
            .iter()
            .find(|party| party.address.eq_ignore_ascii_case(&attendee))
            .ok_or_else(|| ApiError::validation("the attendee this Reply answers is gone"))?;
        if asks_client_to_schedule(mine) {
            return Err(ApiError::new(
                ErrorKind::ReadOnly,
                "this Invitation asks the calendar client to send its Reply, which tca doesn't do",
            ));
        }
        if let Some(reason) = organizer_blocks_scheduling(&people) {
            return Err(ApiError::new(ErrorKind::ReadOnly, reason));
        }
        if !context.scheduling(local.calendar) {
            return Err(ApiError::new(
                ErrorKind::ReadOnly,
                "this server has no CalDAV scheduling, so a Reply couldn't reach the organizer",
            ));
        }
        queue_reply_retry(store, &local, &change.target, &uid, &attendee, &partstat)?;
        return Ok(MutationResult {
            upserted: upserted(store, &context, id, &display),
            removed: vec![],
        });
    }
    // Nothing waits: re-PUT the stored answer from the component that has it.
    // An Override must actually exist and carry the answer: `people` falls
    // back to the Primary, whose answer is not the Override's.
    let scoped = !written.is_empty()
        && local.event.has_override(&written)
        && local.event.people(&written).me(me).is_some_and(answered);
    let recurrence_id = if scoped { written } else { String::new() };
    let people = local.event.people(&recurrence_id);
    let mine = people.me(me).ok_or_else(|| {
        ApiError::new(
            ErrorKind::ReadOnly,
            "tca can't tell which attendee you are in this Account; \
             sync it or give it an email address",
        )
    })?;
    let answer = match partstat(mine.partstat.as_deref()) {
        Partstat::Accepted => "ACCEPTED",
        Partstat::Tentative => "TENTATIVE",
        Partstat::Declined => "DECLINED",
        _ => return Err(ApiError::validation("there is no Reply to retry")),
    };
    if asks_client_to_schedule(mine) {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            "this Invitation asks the calendar client to send its Reply, which tca doesn't do",
        ));
    }
    if let Some(reason) = organizer_blocks_scheduling(&people) {
        return Err(ApiError::new(ErrorKind::ReadOnly, reason));
    }
    if !context.scheduling(local.calendar) {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            "this server has no CalDAV scheduling, so a Reply couldn't reach the organizer",
        ));
    }
    let target = Target {
        calendar: local.calendar,
        href: local.href.clone(),
        recurrence_id,
    };
    queue_reply_retry(
        store,
        &local,
        &target,
        local.event.uid(),
        &mine.address,
        answer,
    )?;
    Ok(MutationResult {
        upserted: upserted(store, &context, id, &display),
        removed: vec![],
    })
}

/// Queues a Retry of one Reply. An answer the server copy already carries is
/// written unchanged by a plain PUT, which RFC 6638 need not answer with a
/// new REPLY, so that retry asks for a resend instead.
fn queue_reply_retry(
    store: &Store,
    local: &LocalEvent,
    target: &Target,
    uid: &str,
    attendee: &str,
    partstat: &str,
) -> Result<(), ApiError> {
    let resend = answer_stored(store, local, attendee, partstat, &target.recurrence_id)?;
    let queued = if resend {
        pending::queue_reply_resend(store, target, uid, attendee, partstat)
    } else {
        pending::queue_reply(store, target, uid, attendee, partstat)
    };
    queued.map_err(pending_error)?;
    Ok(())
}

/// Whether the server copy already carries this answer on the attendee's
/// line, so a plain PUT would write the same PARTSTAT again.
fn answer_stored(
    store: &Store,
    local: &LocalEvent,
    attendee: &str,
    partstat: &str,
    recurrence_id: &str,
) -> Result<bool, ApiError> {
    let Some(row) = store.server_copy(local.calendar, &local.href)? else {
        return Ok(false);
    };
    let Ok(event) = EventResource::parse(&row.raw) else {
        return Ok(false);
    };
    Ok(event.carries_answer(attendee, partstat, recurrence_id))
}

/// Whether a party already carries one of the three answers.
fn answered(party: &crate::ical::Party) -> bool {
    matches!(
        partstat(party.partstat.as_deref()),
        Partstat::Accepted | Partstat::Tentative | Partstat::Declined
    )
}

/// Drops a Pending change or Conflict: the server copy stands again.
/// Answers the Calendar whose Occurrences changed.
pub fn discard_pending_change(store: &mut Store, change_id: i64) -> Result<i64, ApiError> {
    let change = find_change(store, change_id)?
        .ok_or_else(|| ApiError::not_found("no such Pending change"))?;
    if change.state == ChangeState::Reverted {
        // Another push's revert can mark a change Reverted while this
        // one is still sending it: its write may yet land.
        if store.is_in_flight(change.id) {
            return Err(pending_error(PendingError::InFlight));
        }
        // A reverted change is a notice, already stood down: dismissing
        // it must not reverse what happened to the Event since (a reverted
        // Delete no longer owns the Event's tombstone).
        store.remove_change(change.id)?;
    } else {
        pending::discard_change(store, change.id).map_err(pending_error)?;
    }
    Ok(change.target.calendar.raw())
}

/// Sends a Conflict again, replayed onto the server's current copy.
/// Answers the Calendar whose Occurrences changed (their flags did).
pub fn retry_pending_change(store: &Store, change_id: i64) -> Result<i64, ApiError> {
    let change = find_change(store, change_id)?
        .ok_or_else(|| ApiError::not_found("no such Pending change"))?;
    if !matches!(change.state, ChangeState::Conflict(_)) {
        return Err(ApiError::validation("only a Conflict can be retried"));
    }
    pending::retry_change(store, change.id).map_err(pending_error)?;
    Ok(change.target.calendar.raw())
}

/// Every Pending change, Conflict and reverted change, oldest first.
pub fn list_pending_changes(store: &Store) -> Result<Vec<PendingChangeView>, ApiError> {
    let changes = store.pending_changes()?;
    if changes.is_empty() {
        return Ok(vec![]);
    }
    // One replay for the whole list; a tombstoned target has no local
    // view and falls back to its server copy.
    let locals = store.local_events()?;
    let local_of: HashMap<(i64, &str), &LocalEvent> = locals
        .iter()
        .map(|local| ((local.calendar.raw(), local.href.as_str()), local))
        .collect();
    let mut views = Vec::new();
    for change in changes {
        let copy = store
            .server_copy(change.target.calendar, &change.target.href)?
            .and_then(|row| crate::ical::EventResource::parse(&row.raw).ok());
        let local = local_of
            .get(&(change.target.calendar.raw(), change.target.href.as_str()))
            .copied();
        let uid = local
            .map(|local| local.event.uid().to_owned())
            .or_else(|| copy.as_ref().map(|event| event.uid().to_owned()));
        let title = local
            .and_then(|local| local.event.summary())
            .or_else(|| copy.as_ref().and_then(|event| event.summary()));
        let (state, conflict_reason) = match &change.state {
            ChangeState::Pending => ("pending", None),
            ChangeState::Conflict(reason) => ("conflict", Some(reason.clone())),
            ChangeState::Reverted => ("reverted", None),
        };
        views.push(PendingChangeView {
            change_id: change.id.raw(),
            occurrence_id: uid.map(|uid| OccurrenceId {
                calendar_id: change.target.calendar.raw(),
                uid,
                // Stored as the resource writes it; the UI addresses by
                // identity, as get_range hands it out.
                recurrence_id: if change.target.recurrence_id.is_empty() {
                    None
                } else {
                    copy.as_ref()
                        .and_then(|event| event.recurrence_identity(&change.target.recurrence_id))
                },
            }),
            kind: match change.kind.as_str() {
                kind @ ("create" | "retitle" | "edit" | "reply" | "delete" | "split") => {
                    kind.to_owned()
                }
                _ => "unknown".to_owned(),
            },
            state,
            conflict_reason,
            title,
            attempts: change.attempts,
        });
    }
    Ok(views)
}

/// Pending changes and Conflicts, overall and per Account.
pub fn get_sync_status(store: &Store) -> Result<SyncStatus, ApiError> {
    let mut status = SyncStatus {
        pending: 0,
        conflicts: 0,
        accounts: vec![],
    };
    for account in store.accounts()? {
        let counts = store.change_counts(account.id)?;
        status.pending += counts.pending;
        status.conflicts += counts.conflict;
        status.accounts.push(AccountStatus {
            account_id: account.id.raw(),
            email_address: account.account.email_address,
            needs_login: account.needs_login,
            pending: counts.pending,
            conflicts: counts.conflict,
            reverted: counts.reverted,
        });
    }
    Ok(status)
}

/// The one colour validator for Calendar and Category colours: an opaque
/// `#rrggbb` hex value, case-insensitive, normalized to lowercase before it
/// is stored. The preset palette is only a UI convenience, not a limit.
fn normalized_color(color: &str) -> Option<String> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_lowercase()))
}

/// The validation error both colour commands share.
fn invalid_color() -> ApiError {
    ApiError::validation("a colour is one opaque hex value like #6e56cf")
}

/// Sets a Calendar's stored colour (the user picked it in the legend).
/// Colour is a local display preference: a read-only Calendar may be
/// recoloured, but a gone Calendar's colour can't change.
pub fn set_calendar_color(store: &Store, calendar_id: i64, color: &str) -> Result<(), ApiError> {
    let color = normalized_color(color).ok_or_else(invalid_color)?;
    let calendar = live_calendar(store, calendar_id)?;
    store.set_calendar_color(calendar, &color)?;
    Ok(())
}

/// Every configured Category colour, as Accounts and the week view read it.
pub fn get_category_colors(store: &Store) -> Result<Vec<CategoryColorView>, ApiError> {
    Ok(store
        .category_colors()?
        .into_iter()
        .map(|(name, color)| CategoryColorView { name, color })
        .collect())
}

/// Distinct Categories on stored Events, sorted case-insensitively.
pub fn list_known_categories(store: &Store) -> Result<Vec<String>, ApiError> {
    Ok(store.known_categories()?)
}

/// Sets a Category's local display colour, or clears it with `None`. The
/// colour never reaches the server: it is a display preference only.
pub fn set_category_color(
    store: &Store,
    name: &str,
    color: Option<String>,
) -> Result<(), ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ApiError::validation("a Category needs a name"));
    }
    match color {
        Some(color) => {
            let color = normalized_color(&color).ok_or_else(invalid_color)?;
            store.set_category_color(name, &color)?;
        }
        None => {
            store.clear_category_color(name)?;
        }
    }
    Ok(())
}

/// Hides a Calendar from the week view, or shows it again. Visibility is
/// view-only: sync, Reminders, search and the explicit Calendar pickers
/// ignore it; only the default Calendar for a new Event skips hidden ones.
/// A read-only Calendar may be hidden; a gone one can't change.
pub fn set_calendar_hidden(store: &Store, calendar_id: i64, hidden: bool) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    store.set_calendar_hidden(calendar, hidden)?;
    Ok(())
}

/// Switches a Calendar off (dormant) or back on. Independent of hidden;
/// a gone Calendar has no toggle.
pub fn set_calendar_disabled(
    store: &Store,
    calendar_id: i64,
    disabled: bool,
) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    store.set_calendar_disabled(calendar, disabled)?;
    Ok(())
}

/// Sets the local Display name shown instead of the server name. Trimmed;
/// empty clears the override. Stored beside colour/hidden, never written
/// to the server, and allowed on Disabled and Read-only Calendars.
pub fn set_calendar_display_name(
    store: &Store,
    calendar_id: i64,
    display_name: &str,
) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    let name = display_name.trim();
    store.set_calendar_display_name(calendar, (!name.is_empty()).then_some(name))?;
    Ok(())
}

/// Sets the Reminder offset new Events in a Calendar start with (#290), in
/// minutes before the start; `None` clears it. A local preference, never
/// written to the server, and allowed on Disabled and Read-only Calendars
/// but not on a Subscription's. The offset may lie within 366 days of the
/// start, either side.
pub fn set_calendar_default_reminder(
    store: &Store,
    calendar_id: i64,
    default_reminder: Option<i64>,
) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    no_subscription(store, calendar, "given a Default Reminder")?;
    if let Some(minutes) = default_reminder
        && !(-MAX_REMINDER_MINUTES..=MAX_REMINDER_MINUTES).contains(&minutes)
    {
        return Err(ApiError::validation(
            "a Default Reminder must be within 366 days of the start",
        ));
    }
    store.set_calendar_default_reminder(calendar, default_reminder)?;
    Ok(())
}

/// Sets a Read-only Calendar's own Reminders (#375), in minutes before the
/// start for timed Events and relative to an All-day Occurrence's midnight
/// for All-day ones; `None` turns one off, and `silenced` drops the source's
/// own Reminders from the plan. Kept on this machine, never written to the
/// source, so the read-only invariant of ADR 0017 holds. Refused on a
/// writable Calendar, where the Default Reminder is the setting instead.
pub fn set_calendar_reminder(
    store: &Store,
    calendar_id: i64,
    timed: Option<i64>,
    all_day: Option<i64>,
    silenced: bool,
) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    let stored = store
        .calendar(calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    if !stored.read_only {
        return Err(ApiError::validation(format!(
            "{} is writable, so it has a Default Reminder instead of a Calendar Reminder",
            stored.effective_name()
        )));
    }
    for minutes in [timed, all_day].into_iter().flatten() {
        if !(-MAX_REMINDER_MINUTES..=MAX_REMINDER_MINUTES).contains(&minutes) {
            return Err(ApiError::validation(
                "a Calendar Reminder must be within 366 days of the start",
            ));
        }
    }
    store.set_calendar_reminder(
        calendar,
        CalendarReminder {
            timed,
            all_day,
            silenced,
        },
    )?;
    Ok(())
}

/// The furthest a Default Reminder may sit from an Occurrence's start:
/// the span the app plans and quick-creates over, 366 days.
const MAX_REMINDER_MINUTES: i64 = 366 * 24 * 60;

/// Marks one Calendar as the default for new Events (#238), replacing any
/// previous one. A local preference for the whole installation, never
/// written to the server; a gone Calendar can't become the default.
pub fn set_calendar_default(store: &Store, calendar_id: i64) -> Result<(), ApiError> {
    let calendar = live_calendar(store, calendar_id)?;
    no_subscription(store, calendar, "the default for new Events")?;
    store.set_calendar_default(calendar)?;
    Ok(())
}

/// Refuses a preference that only matters for new Events on a
/// Subscription's Calendar, where no Event can ever be created.
fn no_subscription(store: &Store, calendar: CalendarId, what: &str) -> Result<(), ApiError> {
    match store.calendar(calendar)? {
        Some(stored) if stored.subscription.is_some() => Err(ApiError::new(
            ErrorKind::ReadOnly,
            format!(
                "{} is a read-only Subscription and can't be {what}",
                stored.effective_name()
            ),
        )),
        _ => Ok(()),
    }
}

/// A Calendar whose display preferences may change: one that exists and
/// is not gone from the server.
fn live_calendar(store: &Store, calendar_id: i64) -> Result<CalendarId, ApiError> {
    let calendar = CalendarId::from_raw(calendar_id);
    let stored = store
        .calendar(calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    if stored.gone {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            format!(
                "{} is gone from the server and can't be changed",
                stored.effective_name()
            ),
        ));
    }
    Ok(calendar)
}

/// Every Calendar of every Account.
pub fn remove_calendar(store: &mut Store, calendar_id: i64) -> Result<(), ApiError> {
    let calendar = CalendarId::from_raw(calendar_id);
    let removed = store
        .remove_gone_calendar(calendar)
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?;
    if !removed {
        return Err(ApiError::validation("only a gone Calendar can be removed"));
    }
    Ok(())
}

pub fn list_calendars(store: &Store) -> Result<Vec<CalendarView>, ApiError> {
    Ok(store
        .all_calendars()?
        .into_iter()
        .map(|calendar| CalendarView {
            id: calendar.id.raw(),
            account_id: calendar.account.map(AccountId::raw),
            subscription: calendar
                .subscription
                .clone()
                .map(|subscription| SubscriptionView {
                    url: subscription.url,
                    kind: subscription.kind.as_str(),
                    last_refresh: subscription.last_refresh.map(|at| at.to_string()),
                    last_error: subscription.last_error,
                }),
            name: calendar.effective_name().to_owned(),
            server_name: calendar.display_name,
            display_name_override: calendar.display_name_override,
            default_reminder: calendar.default_reminder,
            calendar_reminder_timed: calendar.calendar_reminder.timed,
            calendar_reminder_all_day: calendar.calendar_reminder.all_day,
            source_reminders_silenced: calendar.calendar_reminder.silenced,
            gone: calendar.gone,
            disabled: calendar.disabled,
            read_only: calendar.read_only,
            color: calendar.color,
            hidden: calendar.hidden,
            is_default: calendar.is_default,
        })
        .collect())
}

fn display_zone(name: &str) -> Result<TimeZone, ApiError> {
    TimeZone::get(name)
        .map_err(|_| ApiError::validation(format!("{name:?} is not a known time zone")))
}

fn find_change(store: &Store, change_id: i64) -> Result<Option<PendingChange>, ApiError> {
    Ok(store
        .pending_changes()?
        .into_iter()
        .find(|change| change.id.raw() == change_id))
}

pub(crate) fn find_event(store: &Store, id: &OccurrenceId) -> Result<LocalEvent, ApiError> {
    store
        .local_event(CalendarId::from_raw(id.calendar_id), &id.uid)?
        .ok_or_else(|| ApiError::not_found("that Event no longer exists"))
}

/// The Occurrence `id` names. Its identity bounds where to look; a one-off
/// Event has only one.
fn find_placed(local: &LocalEvent, id: &OccurrenceId, display: &TimeZone) -> Option<Placed> {
    let window = match id.recurrence_id.as_deref() {
        Some(identity) => {
            let day: Date = jiff::fmt::strtime::parse("%Y%m%d", identity.get(..8)?)
                .ok()?
                .to_date()
                .ok()?;
            let at = day.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp();
            let reach = jiff::SignedDuration::from_hours(24 * OVERRIDE_REACH_DAYS);
            at.saturating_sub(reach).ok()?..at.saturating_add(reach).ok()?
        }
        // Every Occurrence of a Series has an identity; a one-off has a
        // single Occurrence, wherever get_range found it.
        None if local.event.is_series() => return None,
        None => Timestamp::MIN..Timestamp::MAX,
    };
    local
        .event
        .placed(window, display)
        .into_iter()
        .find(|one| one.recurrence_id == id.recurrence_id)
}

/// What a whole-Event write may change.
#[derive(Clone, Copy)]
enum Write {
    /// The Event's own fields.
    Fields,
    /// Only its Reminders.
    Reminders,
    /// The user's own attendee line (a Reply).
    Reply,
    /// Delete it.
    Delete,
}

/// The Event a whole-Event write may change, or why it may not.
fn editable(
    store: &Store,
    context: &Context,
    id: &OccurrenceId,
    scope: Scope,
    write: Write,
) -> Result<LocalEvent, ApiError> {
    let calendar = CalendarId::from_raw(id.calendar_id);
    if store.live_resources_with_uid(calendar, &id.uid)? > 1 {
        // Mid-sync (a renamed resource stored before the old one's
        // deletion) or a server that broke RFC 4791's UID rule: which
        // resource the UI means can't be told.
        return Err(ApiError::validation(
            "this Event is stored twice in its Calendar; try again after the next sync",
        ));
    }
    let local = find_event(store, id)?;
    let calendar = store
        .calendar(local.calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    writable(&calendar)?;
    // A stale identity must not reach the whole Event it was part of.
    if id.recurrence_id.is_some() && find_placed(&local, id, &TimeZone::UTC).is_none() {
        return Err(ApiError::not_found("that Occurrence no longer exists"));
    }
    // Only an incoming Invitation is the user's to answer.
    if matches!(write, Write::Reply) && !context.is_invitation(&local) {
        return Err(ApiError::validation(
            "only an Invitation from someone else can be answered",
        ));
    }
    if local.event.organizer_with_attendees() {
        let may_change = match write {
            Write::Reminders => true,
            Write::Reply => true,
            // An incoming Invitation is the one Event with attendees the
            // user may delete whole; one they organize stays read-only.
            Write::Delete if !context.is_invitation(&local) => false,
            // Without an address, the user can't be told from any other
            // attendee: never guess that the Event is theirs to delete.
            Write::Delete if context.me(local.calendar).is_empty() => {
                return Err(ApiError::new(
                    ErrorKind::ReadOnly,
                    "tca can't tell which attendee you are in this Account; \
                     sync it or give it an email address",
                ));
            }
            Write::Delete => true,
            Write::Fields => false,
        };
        if !may_change {
            return Err(ApiError::new(
                ErrorKind::ReadOnly,
                "an Event with attendees can't be changed in tca yet, only answered",
            ));
        }
    }
    if scope != Scope::All && id.recurrence_id.is_none() {
        return Err(ApiError::validation(
            "that scope applies to one Occurrence of a Series",
        ));
    }
    // A resource that no longer repeats has no following Occurrences to
    // split at, though a retained Override is still "this one".
    if scope == Scope::ThisAndFollowing && !local.event.is_series() {
        return Err(ApiError::validation(
            "that scope applies to one Occurrence of a Series",
        ));
    }
    Ok(local)
}

/// Refuses a write to a Calendar the user can't change: gone from the
/// server, Disabled (dormant), or Read-only there.
fn writable(calendar: &StoredCalendar) -> Result<(), ApiError> {
    if calendar.gone {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            format!(
                "{} is gone from the server and can't be changed",
                calendar.effective_name()
            ),
        ));
    }
    if calendar.disabled {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            format!(
                "{} is disabled and can't be changed",
                calendar.effective_name()
            ),
        ));
    }
    if calendar.read_only {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            format!(
                "{} is a read-only Calendar and can't be changed",
                calendar.effective_name()
            ),
        ));
    }
    Ok(())
}

/// The scope a card really reaches: a retained Override (a card of a
/// resource that no longer repeats) is its own component, so the "all" a
/// non-Series UI sends means "this one" for it, never the former Primary.
/// An Invitation is the organizer's and stays whole.
fn card_scope(local: &LocalEvent, id: &OccurrenceId, scope: Scope, invitation: bool) -> Scope {
    if !invitation && id.recurrence_id.is_some() && !local.event.is_series() {
        Scope::ThisOne
    } else {
        scope
    }
}

fn whole(local: &LocalEvent) -> Target {
    Target {
        calendar: local.calendar,
        href: local.href.clone(),
        recurrence_id: String::new(),
    }
}

fn pending_error(err: PendingError) -> ApiError {
    match err {
        PendingError::WrongState(why) => ApiError::validation(why),
        PendingError::InFlight => ApiError::new(ErrorKind::AlreadySynced, err.to_string()),
        other => ApiError::new(ErrorKind::Internal, other.to_string()),
    }
}

/// What the store knows around an Event: whose Calendar it is in.
struct Context {
    calendar_names: HashMap<i64, String>,
    gone_calendars: HashSet<i64>,
    /// Calendars whose Events can't be edited: Read-only or Disabled.
    unwritable_calendars: HashSet<i64>,
    disabled_calendars: HashSet<i64>,
    /// The user's addresses per Calendar, from its Account.
    me_by_calendar: HashMap<i64, Vec<String>>,
    /// Accounts whose principal offers CalDAV scheduling.
    scheduling_calendars: HashSet<i64>,
    /// Whether each Calendar's server is known to write `SCHEDULE-STATUS`.
    status_written_by_calendar: HashMap<i64, Option<bool>>,
    /// Booked Occurrences' Time entries, per Event (Calendar and UID),
    /// then per recurrence identity (empty for a one-off).
    tracked: HashMap<(i64, String), HashMap<String, i64>>,
}

/// An Event's flags, the same for each of its Occurrences.
struct Facts {
    series: bool,
    invitation: bool,
    read_only: bool,
    /// Its Calendar is Read-only or Disabled, so it can't be edited.
    calendar_read_only: bool,
    /// Its Calendar is Disabled (dormant).
    calendar_disabled: bool,
    /// The user's addresses in the Event's Calendar, for what differs per
    /// Occurrence.
    me: Vec<String>,
    /// The Time entry each booked Occurrence went into, by recurrence
    /// identity (empty for a one-off).
    tracked: HashMap<String, i64>,
}

impl Context {
    fn of(store: &Store) -> Result<Self, ApiError> {
        let accounts = store.accounts()?;
        let addresses: HashMap<i64, Vec<String>> = accounts
            .iter()
            .map(|account| (account.id.raw(), account_addresses(account)))
            .collect();
        let scheduling: HashSet<i64> = accounts
            .iter()
            .filter(|account| account.scheduling_available)
            .map(|account| account.id.raw())
            .collect();
        let mut context = Self {
            calendar_names: HashMap::new(),
            gone_calendars: HashSet::new(),
            unwritable_calendars: HashSet::new(),
            disabled_calendars: HashSet::new(),
            me_by_calendar: HashMap::new(),
            scheduling_calendars: HashSet::new(),
            status_written_by_calendar: HashMap::new(),
            tracked: HashMap::new(),
        };
        for (occurrence, entry) in store.tracked_occurrences()? {
            context
                .tracked
                .entry((occurrence.calendar.raw(), occurrence.uid))
                .or_default()
                .insert(occurrence.recurrence_id, entry);
        }
        for calendar in store.all_calendars()? {
            let me = calendar
                .account
                .and_then(|account| addresses.get(&account.raw()))
                .cloned()
                .unwrap_or_default();
            context
                .calendar_names
                .insert(calendar.id.raw(), calendar.effective_name().to_owned());
            if calendar.gone {
                context.gone_calendars.insert(calendar.id.raw());
            }
            if calendar.read_only || calendar.disabled {
                context.unwritable_calendars.insert(calendar.id.raw());
            }
            if calendar.disabled {
                context.disabled_calendars.insert(calendar.id.raw());
            }
            context.me_by_calendar.insert(calendar.id.raw(), me);
            if calendar
                .account
                .is_some_and(|account| scheduling.contains(&account.raw()))
            {
                context.scheduling_calendars.insert(calendar.id.raw());
            }
            context.status_written_by_calendar.insert(
                calendar.id.raw(),
                accounts
                    .iter()
                    .find(|account| Some(account.id) == calendar.account)
                    .and_then(|account| account.schedule_status_written),
            );
        }
        Ok(context)
    }

    fn me(&self, calendar: CalendarId) -> &[String] {
        self.me_by_calendar
            .get(&calendar.raw())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Whether the Account behind `calendar` can deliver scheduling messages.
    fn scheduling(&self, calendar: CalendarId) -> bool {
        self.scheduling_calendars.contains(&calendar.raw())
    }

    /// Whether that server is known to write `SCHEDULE-STATUS` (`None`:
    /// not learned yet).
    fn status_written(&self, calendar: CalendarId) -> Option<bool> {
        self.status_written_by_calendar
            .get(&calendar.raw())
            .copied()
            .flatten()
    }

    /// Whether the Event is an Invitation: organized by someone else and
    /// naming attendees. Without an address to tell the user by, any
    /// organized Event with attendees counts as one.
    fn is_invitation(&self, local: &LocalEvent) -> bool {
        local.event.is_invitation(self.me(local.calendar))
    }

    fn facts(&self, local: &LocalEvent) -> Facts {
        let me = self.me(local.calendar);
        let calendar_read_only = self.unwritable_calendars.contains(&local.calendar.raw());
        Facts {
            tracked: self
                .tracked
                .get(&(local.calendar.raw(), local.event.uid().to_owned()))
                .cloned()
                .unwrap_or_default(),
            me: me.to_vec(),
            series: local.event.is_series(),
            invitation: self.is_invitation(local),
            read_only: local.event.organizer_with_attendees()
                || self.gone_calendars.contains(&local.calendar.raw())
                || calendar_read_only,
            calendar_read_only,
            calendar_disabled: self.disabled_calendars.contains(&local.calendar.raw()),
        }
    }
}

fn view(local: &LocalEvent, one: &Placed, facts: &Facts, display: &TimeZone) -> OccurrenceView {
    let (all_day, start, end) = match one.occurrence.when {
        When::AllDay { start, end } => (
            true,
            Moment::Date(start.to_string()),
            Moment::Date(end.to_string()),
        ),
        When::Timed { start, end } => {
            let moment = |at: Timestamp, written: Option<jiff::civil::DateTime>| {
                let local =
                    written.unwrap_or_else(|| at.to_zoned_datetime(display.clone()).datetime());
                Moment::Timed(ZonedTime {
                    local: local.strftime("%Y-%m-%dT%H:%M:%S").to_string(),
                    zone_id: one.zone.clone(),
                    instant_utc: at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
                })
            };
            (
                false,
                moment(start, one.local.map(|(start, _)| start)),
                moment(end, one.local.map(|(_, end)| end)),
            )
        }
    };
    let written = one
        .recurrence_id
        .as_deref()
        .and_then(|identity| local.event.written_recurrence_id(identity))
        .unwrap_or_default();
    OccurrenceView {
        id: OccurrenceId {
            calendar_id: local.calendar.raw(),
            uid: local.event.uid().to_owned(),
            recurrence_id: one.recurrence_id.clone(),
        },
        title: one.occurrence.summary.clone(),
        description: local
            .event
            .description(&written)
            .filter(|description| !description.is_empty()),
        categories: local.event.categories(&written),
        class: local.event.class(&written),
        all_day,
        start,
        end,
        is_series: facts.series,
        is_first: local
            .event
            .is_first_occurrence(one.recurrence_id.as_deref()),
        is_override: one.occurrence.overridden,
        is_invitation: facts.invitation,
        foreign_zone: foreign(one, display),
        read_only: facts.read_only,
        calendar_read_only: facts.calendar_read_only,
        calendar_disabled: facts.calendar_disabled,
        declined: facts.invitation && declined(local, one, &facts.me),
        pending: local.pending,
        conflict: local.conflict,
        tracked_entry_id: tracked_entry_id(
            &local.event,
            &facts.tracked,
            one.recurrence_id.as_deref(),
        ),
    }
}

/// The Time entry tracked into `event`'s Occurrence `recurrence_id`, from
/// the Event's tracked keys (`''` for a one-off). The Primary keeps its
/// entry when a rule is added or removed (#312): its key turns from `''`
/// into its DTSTART identity, or back, so for the Primary either form
/// counts. Other Occurrences match their own key only.
pub(crate) fn tracked_entry_id(
    event: &EventResource,
    tracked: &HashMap<String, i64>,
    recurrence_id: Option<&str>,
) -> Option<i64> {
    if let Some(&entry) = tracked.get(recurrence_id.unwrap_or_default()) {
        return Some(entry);
    }
    let names_primary = |key: Option<&str>| key.is_none() || event.is_first_occurrence(key);
    if tracked.is_empty() || !names_primary(recurrence_id) {
        return None;
    }
    tracked
        .iter()
        .find(|(key, _)| names_primary((!key.is_empty()).then_some(key.as_str())))
        .map(|(_, &entry)| entry)
}

/// Whether an Occurrence was written on a clock other than the Display
/// zone's: its written start differs from the same instant in the Display
/// zone. Told by the clock, never the name, so Exchange TZIDs, custom
/// VTIMEZONEs and IANA aliases read right. UTC is how an Event was
/// written, not a zone someone chose, so it is never foreign; Floating
/// and All-day times belong to no zone.
fn foreign(one: &Placed, display: &TimeZone) -> bool {
    let (Some(zone), Some((written, _)), When::Timed { start, .. }) =
        (one.zone.as_deref(), one.local, one.occurrence.when)
    else {
        return false;
    };
    zone != "UTC" && start.to_zoned_datetime(display.clone()).datetime() != written
}

fn sort_key(one: &Placed, display: &TimeZone) -> Timestamp {
    match one.occurrence.when {
        When::Timed { start, .. } => start,
        When::AllDay { start, .. } => start
            .to_zoned_datetime(display.clone())
            .map_or(Timestamp::MIN, |zoned| zoned.timestamp()),
    }
}

/// Whether the user declined this Occurrence: its Override's attendees
/// when it has one, the Series' otherwise.
fn declined(local: &LocalEvent, one: &Placed, me: &[String]) -> bool {
    let written = one
        .recurrence_id
        .as_deref()
        .and_then(|identity| local.event.written_recurrence_id(identity))
        .unwrap_or_default();
    local
        .event
        .people(&written)
        .attendees
        .iter()
        .any(|attendee| {
            attendee.is_me(me) && partstat(attendee.partstat.as_deref()) == Partstat::Declined
        })
}

/// Whether a party's line asks the calendar client, not the server, to send
/// its scheduling messages (RFC 6638 `SCHEDULE-AGENT=CLIENT`).
fn asks_client_to_schedule(party: &crate::ical::Party) -> bool {
    party
        .schedule_agent
        .as_deref()
        .is_some_and(|agent| agent.eq_ignore_ascii_case("CLIENT"))
}

/// Whether the organizer's line suppresses the server's scheduling messages
/// (RFC 6638 §3.2.2.3): with `SCHEDULE-AGENT=NONE` or `CLIENT` an attendee PUT
/// stores the answer but nothing is delivered.
fn organizer_blocks_scheduling(people: &crate::ical::People) -> Option<&'static str> {
    let agent = people.organizer.as_ref()?.schedule_agent.as_deref()?;
    if agent.eq_ignore_ascii_case("NONE") {
        Some("this Invitation's organizer turned scheduling off, so a Reply wouldn't be delivered")
    } else if agent.eq_ignore_ascii_case("CLIENT") {
        Some("this Invitation's organizer left scheduling to the client, which tca doesn't do")
    } else {
        None
    }
}

fn partstat(written: Option<&str>) -> Partstat {
    match written.map(str::to_ascii_uppercase).as_deref() {
        None | Some("NEEDS-ACTION") => Partstat::NeedsAction,
        Some("ACCEPTED") => Partstat::Accepted,
        Some("DECLINED") => Partstat::Declined,
        Some("TENTATIVE") => Partstat::Tentative,
        Some("DELEGATED") => Partstat::Delegated,
        Some(_) => Partstat::Unknown,
    }
}

/// The Reply state (decision #22): a queued Reply is pending unless one is a
/// Conflict (failed, and the one that blocks the rest). Without one, a
/// present `SCHEDULE-STATUS` decides; otherwise a stored answer reads as sent
/// by its read-back, except on a server known to write the status, where a
/// missing one means this Reply is not confirmed yet.
fn reply_state(
    store: &Store,
    local: &LocalEvent,
    written: &str,
    people: &crate::ical::People,
    me: &[String],
    status_written: Option<bool>,
) -> Result<Option<ReplyState>, ApiError> {
    // A Reply to the whole Event answers every Occurrence; one scoped to
    // an Occurrence (its RECURRENCE-ID as written) answers that one.
    let replies: Vec<_> = store
        .pending_changes()?
        .into_iter()
        .filter(|change| {
            change.kind == "reply"
                && change.target.calendar == local.calendar
                && change.target.href == local.href
                && (change.target.recurrence_id.is_empty()
                    || change
                        .target
                        .recurrence_id
                        .trim()
                        .eq_ignore_ascii_case(written.trim()))
                && change.state != ChangeState::Reverted
        })
        .collect();
    // The newest applicable Reply wins: a later answer for this Occurrence
    // speaks for it even while an older whole-Series one waits (the
    // pending-change list still shows that one).
    if let Some(reply) = replies.last() {
        return Ok(Some(match reply.state {
            ChangeState::Conflict(_) => ReplyState::Failed,
            _ => ReplyState::Pending,
        }));
    }
    let Some(mine) = people.me(me) else {
        return Ok(None);
    };
    if matches!(partstat(mine.partstat.as_deref()), Partstat::NeedsAction) {
        return Ok(None);
    }
    let status = people
        .organizer
        .as_ref()
        .and_then(|organizer| organizer.schedule_status.as_deref());
    // RFC 6638 §3.2.9: 1.0 is a delivery attempt still in progress.
    if status.is_some_and(|status| status == "1.0") {
        return Ok(Some(ReplyState::Pending));
    }
    if status_written == Some(true) {
        // This server reports delivery: only its status is trusted.
        return Ok(match status {
            Some(status) if status.starts_with(['3', '5']) => Some(ReplyState::Failed),
            Some(status) if status.starts_with('1') => Some(ReplyState::Sent),
            _ => None,
        });
    }
    Ok(
        if status.is_some_and(|status| status.starts_with(['3', '5'])) {
            Some(ReplyState::Failed)
        } else {
            Some(ReplyState::Sent)
        },
    )
}
