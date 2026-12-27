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

use std::collections::{HashMap, HashSet};

use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};
use serde::{Deserialize, Serialize};

pub use crate::api::{ApiError, ErrorField, ErrorKind, range_window};
use crate::{
    account::account_addresses,
    api::display_zone,
    attendees::{self, AttendeeInput, AttendeesEdit, DeliveryState},
    editing,
    history::ActionKind,
    ical::{
        AttendeeChange, AttendeeRole, CalendarReminder, Changes, Edit, EventClass, EventResource,
        EventTransparency, Recurrence, RecurrenceChange, RecurrenceEnd, RecurrenceProblem,
        RecurrenceView, When,
    },
    import,
    intent::Intent,
    invitation_changes::{self, InvitationChange},
    logging::{Category, Field, Level, Operation, Record},
    pending::{self, PendingError},
    preferences,
    store::{
        CalendarId, ChangeState, ContactEditOutcome, LocalEvent, PendingChange, Store,
        StoredAccount, StoredCalendar, StoredReminderAction, StoredReminderFiring, Target,
    },
    undo, views,
};

/// `calendarChanged`'s payload: the Calendars whose Occurrences changed.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarChanged {
    pub calendar_ids: Vec<i64>,
}

/// The interface's language as the user chose it (#750). The core stores it
/// and stays English itself; the shell resolves it to a locale.
#[derive(specta::Type, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LanguagePreference {
    /// Follow the operating system's preferred languages.
    #[default]
    System,
    En,
    De,
}

impl LanguagePreference {
    pub(crate) fn as_stored(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::En => "en",
            Self::De => "de",
        }
    }

    pub(crate) fn from_stored(stored: &str) -> Option<Self> {
        [Self::System, Self::En, Self::De]
            .into_iter()
            .find(|preference| preference.as_stored() == stored)
    }
}

/// `languageChanged`'s payload and `get_language`'s answer: the preference
/// and the one locale the window and the tray both present in.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageState {
    pub preference: LanguagePreference,
    /// The effective BCP-47 locale, such as `en-GB` or `de-AT`.
    pub locale: String,
}

/// `syncStatusChanged`'s payload and `sync_activity`'s answer: the live
/// Sync activity snapshot, so the UI can show which sources are working and
/// how far the known Calendar work plan has come.
#[derive(specta::Type, Clone, Debug, Default, PartialEq, Eq, Serialize)]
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
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncOutcome {
    /// Opaque, unique per emission within a session: the live event and the
    /// queued copy of one emission share it, two identical syncs don't.
    pub id: u64,
    pub accounts: Vec<crate::sync::AccountSyncReport>,
}

impl From<RecurrenceProblem> for ApiError {
    fn from(problem: RecurrenceProblem) -> Self {
        let field = match problem {
            RecurrenceProblem::Interval => ErrorField::Interval,
            RecurrenceProblem::Weekdays => ErrorField::Weekdays,
            RecurrenceProblem::Count => ErrorField::Count,
            RecurrenceProblem::Until => ErrorField::Until,
        };
        Self::validation(problem.message()).with_field(field)
    }
}

/// Addresses one Occurrence: its Calendar, its Event's UID, and its
/// identity within a Series (`null` for a one-off Event, or for the whole
/// Event where a result says so).
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OccurrenceId {
    pub calendar_id: i64,
    pub uid: String,
    pub recurrence_id: Option<String>,
}

/// Which Occurrences of a Series an edit reaches.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    ThisOne,
    ThisAndFollowing,
    All,
}

/// A point in time as the UI gets it: a timed value, or a plain date for
/// an All-day Event.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Moment {
    Timed(ZonedTime),
    /// `YYYY-MM-DD`; an All-day end is exclusive.
    Date(String),
}

/// A timed value: the wall clock it was written on, that clock's zone
/// (`null` for Floating time) and the instant.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZonedTime {
    /// `YYYY-MM-DDTHH:MM:SS` on the Event's own clock.
    pub local: String,
    pub zone_id: Option<String>,
    /// RFC 3339 in UTC.
    pub instant_utc: String,
}

/// A timed endpoint edit: a wall-clock string, or an exact zoned instant.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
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
    /// Whether it blocks the user's time: its own TRANSP, else the
    /// Series', else Busy.
    pub transparency: EventTransparency,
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
    /// tca may not change it: its Calendar takes no writes, or it is a
    /// Meeting that is not the user's to change (ADR 0024).
    pub read_only: bool,
    /// The read-only cause is a Read-only Calendar, not the Event itself.
    pub calendar_read_only: bool,
    /// The read-only cause is a Disabled (dormant) Calendar.
    pub calendar_disabled: bool,
    /// An Invitation the user declined: not planned time.
    pub declined: bool,
    /// Its organizer called it off (`STATUS:CANCELLED`).
    pub cancelled: bool,
    /// The user organizes it, but its server can't tell the attendees of a
    /// change: why it is read-only.
    pub unscheduled: bool,
    /// The server could not deliver the user's Reply, or an Invitation to
    /// an Event they organize.
    pub delivery_failed: bool,
    /// The organizer changed the time, place or repeat of this Invitation, or of
    /// its whole Series, and the user has not dismissed that yet.
    pub changed: bool,
    pub pending: bool,
    pub conflict: bool,
}

/// One block of time an attendee is busy, as wall clock in the Display
/// zone (`YYYY-MM-DDTHH:MM`).
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BusyPeriod {
    /// Wall clock in the Display zone, `YYYY-MM-DDTHH:MM`.
    pub start: String,
    pub end: String,
    /// The same endpoints as RFC 3339 UTC instants: across a DST change the
    /// wall clock may read backwards, the instants never do.
    pub start_utc: String,
    pub end_utc: String,
}

/// One attendee's availability for a meeting being planned.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttendeeAvailability {
    pub address: String,
    pub name: Option<String>,
    /// Busy blocks inside the asked range, merged and in order.
    pub busy: Vec<BusyPeriod>,
    /// Why the answer is not complete, when it isn't (a failed query, or a
    /// busy list cut at the cap): never read as free.
    pub unknown: Option<String>,
    /// Required attendees decide a common free time; optional ones don't.
    pub required: bool,
}

/// What the find-a-time dialog shows: the attendees' busy time, the user's
/// own, and why the server couldn't be asked when it couldn't.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeBusyView {
    pub attendees: Vec<AttendeeAvailability>,
    pub own: Vec<BusyPeriod>,
    /// The asked range, wall clock in the Display zone.
    pub from: String,
    pub to: String,
    /// Why nobody could be asked, when nobody could: the own row still
    /// stands.
    pub unavailable: Option<String>,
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
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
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

/// [`get_calendar_range`]'s question. Dates are in the Display zone; both
/// ends are included.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarRangeQuery {
    pub from_date: String,
    pub to_date: String,
    /// The Calendars to show; empty means none.
    pub calendar_ids: Vec<i64>,
    /// An IANA zone name, from `Intl`.
    pub display_zone: String,
}

/// A spelling suggestion from the optional local model (ADR 0009): the
/// span it replaces, as character indices into the submitted text, and the
/// replacement. Structural validity is the contract; correctness is not.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpellingSuggestion {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

/// [`get_calendar_range`]'s answer.
#[derive(specta::Type, Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarRangeView {
    pub occurrences: Vec<OccurrenceView>,
}

/// An organizer, as the popover shows them.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonView {
    pub email: String,
    pub name: Option<String>,
    /// The user, by any of their Account's addresses.
    pub is_me: bool,
}

/// An attendee, as the popover shows them.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttendeeView {
    pub email: String,
    pub name: Option<String>,
    pub role: AttendeeRole,
    /// Their answer.
    pub partstat: Partstat,
    /// How far the server got with their Invitation; `null` when it did not
    /// say.
    pub delivery: Option<DeliveryState>,
    /// The user, by any of their Account's addresses.
    pub is_me: bool,
}

#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplyState {
    Pending,
    Sent,
    Failed,
}

/// [`get_occurrence`]'s answer: everything the popover shows.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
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
    /// How the Event repeats: its kind, a summary, the structured rule when
    /// the editor can represent it, and the days a weekly save resolves to
    /// per scope.
    pub recurrence: RecurrenceView,
    pub meeting_url: Option<String>,
    /// The change the server did not take, other than a Reply, which has
    /// its own state.
    pub conflict: Option<ConflictView>,
    /// Every undismissed change to the Invitation's time, place or repeat, when one
    /// concerns this Occurrence.
    pub invitation_changes: Vec<InvitationChange>,
}

/// A Conflict on the shown Event, as the popover explains and settles it.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictView {
    pub change_id: i64,
    /// As in [`PendingChangeView::conflict_reason`].
    pub reason: String,
}

/// One Reminder in an Occurrence's plan.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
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
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MutationResult {
    /// The addressed Occurrence(s) as they now are.
    pub upserted: Vec<OccurrenceView>,
    /// Occurrences gone; a `null` `recurrenceId` means every Occurrence
    /// of that Event.
    pub removed: Vec<OccurrenceId>,
    /// The action Undo would reverse, if this made one that can be: what
    /// the toast's Undo button names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undo: Option<u32>,
}

/// [`preview_ics_import`]'s answer: what an `.ics` file holds, before
/// anything is written.
#[derive(specta::Type, Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub events: Vec<ImportPreviewEvent>,
    pub skipped: Vec<ImportSkipped>,
}

/// One importable Event in a preview.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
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
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSkipped {
    pub summary: Option<String>,
    pub reason: String,
}

/// [`import_ics`]'s answer: what landed as Pending Creates and what did not.
#[derive(specta::Type, Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub imported: Vec<ImportedEvent>,
    pub skipped: Vec<ImportSkipped>,
}

/// One Event an import queued.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedEvent {
    pub uid: String,
    pub summary: String,
    pub href: String,
}

/// A Calendar, as the UI lists it.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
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
    /// Its server delivers Invitations and Replies (RFC 6638).
    pub schedules: bool,
    /// The Calendar's stored colour, one of the picker's swatches.
    pub color: String,
    /// The user hid it from the week view.
    pub hidden: bool,
    /// The one default Calendar for new Events (#238), across Accounts.
    pub is_default: bool,
}

/// The Subscription a Calendar belongs to, as Accounts shows it.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionView {
    /// The normalized URL: the Subscription's identity.
    pub url: String,
    /// `feed` or `caldav`.
    pub kind: crate::store::SubscriptionKind,
    /// When a refresh last succeeded (RFC 3339), if ever.
    pub last_refresh: Option<String>,
    /// Why the last refresh failed; `null` after a success. Names the
    /// host, never the URL.
    pub last_error: Option<String>,
}

/// Someone to suggest as an attendee: met in a past Event of the Calendar, or
/// invited in it by the user.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonSuggestion {
    /// The address without its `mailto:`.
    pub email: String,
    pub name: Option<String>,
}

/// A person a Calendar learned from its Events and the attendees the user
/// added, as Settings lists them.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LearnedContactView {
    pub calendar_id: i64,
    pub calendar_name: String,
    /// The address without its `mailto:`.
    pub email: String,
    pub name: Option<String>,
    /// Whether the user edited it, so that nothing is learned about it.
    pub edited: bool,
}

/// One Category's local display colour, as Accounts lists it.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryColorView {
    pub name: String,
    pub color: String,
}

/// A Pending change, as the status list shows it.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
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

#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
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
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub pending: u32,
    pub conflicts: u32,
    pub accounts: Vec<AccountStatus>,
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
    if people.declined_by(&me) {
        return Ok(false);
    }
    let Ok(trigger) = reminder.trigger_at.parse::<Timestamp>() else {
        return Ok(false);
    };
    let display = display_zone(zone_name)?;
    Ok(plans_at(
        &local,
        recurrence_id,
        trigger,
        &display,
        stored.reminder_in_effect(),
    ))
}

/// Whether the Event's own Reminders, or `reminder` of its Calendar, plan
/// one for this Occurrence at `trigger`.
fn plans_at(
    local: &LocalEvent,
    recurrence_id: &str,
    trigger: Timestamp,
    display: &TimeZone,
    reminder: CalendarReminder,
) -> bool {
    local
        .event
        .reminders_with_calendar(
            trigger..trigger + SignedDuration::from_secs(1),
            display,
            reminder,
        )
        .iter()
        .any(|planned| planned.recurrence_id.as_deref().unwrap_or("") == recurrence_id)
}

/// What one pass over a [`ReminderSource`] asks for.
struct DuePass {
    from: Timestamp,
    to: Timestamp,
    /// An Event that ended by then is over and reminds of nothing.
    ended_by: Timestamp,
    calendars: HashMap<CalendarId, Reminding>,
}

/// A Calendar that reminds.
struct Reminding {
    /// The user's addresses in its Account.
    me: Vec<String>,
    /// A Read-only Calendar's own Reminder applies to its Events, the same
    /// rule the projection follows (#375).
    reminder: CalendarReminder,
}

impl Reminding {
    /// Whether the user still wants to hear of an Occurrence: it is not
    /// cancelled, and they did not decline it.
    fn wants(&self, local: &LocalEvent, recurrence_id: &str) -> bool {
        !local.event.occurrence_cancelled(recurrence_id)
            && !local.event.people(recurrence_id).declined_by(&self.me)
    }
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
        // expansion below is still a correct answer and must run. The error
        // is said out loud rather than collapsed into a cold projection.
        let projected = match store.reminder_projection(from, to, &display) {
            Ok(projected) => projected,
            Err(err) => {
                Record::new(Level::Warn, Category::Reminder, Operation::REMINDER)
                    .with_error(&err)
                    .emit();
                None
            }
        };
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
        let pass = DuePass {
            from,
            // The snapshot only holds what was read: never plan past its
            // end, however the caller rounds the window.
            to: to.min(self.to),
            ended_by,
            calendars: self.reminding_calendars(),
        };
        // One Reminder per Event, Occurrence and trigger, whichever
        // Calendars hold copies: the copy in a visible Calendar is shown,
        // and settling it settles them all.
        let mut found = OneCopyEach::new(&self.calendars);
        for action in &self.actions {
            if let Some((key, view)) = self.due_snooze(action, &pass) {
                found.keep(key, view);
            }
        }
        match &self.projected {
            Some(projected) => {
                for firing in projected {
                    if let Some((key, view)) = self.due_firing(firing, &pass) {
                        found.keep(key, view);
                    }
                }
            }
            None => {
                for local in &self.events {
                    self.expand_due(local, &pass, &mut found);
                }
            }
        }
        let mut found = found.found;
        found.sort_by(|a, b| a.trigger_at.cmp(&b.trigger_at).then(a.uid.cmp(&b.uid)));
        Ok(found)
    }

    /// The Calendars that remind: neither Gone nor Disabled.
    fn reminding_calendars(&self) -> HashMap<CalendarId, Reminding> {
        let addresses: HashMap<_, _> = self
            .accounts
            .iter()
            .map(|account| (account.id, account_addresses(account)))
            .collect();
        self.calendars
            .iter()
            .filter(|calendar| !calendar.gone && !calendar.disabled)
            .map(|calendar| {
                let me = calendar
                    .account
                    .and_then(|account| addresses.get(&account))
                    .cloned()
                    .unwrap_or_default();
                let reminder = calendar.reminder_in_effect();
                (calendar.id, Reminding { me, reminder })
            })
            .collect()
    }

    /// The Reminder `action` Snoozed, when its Snooze ends in the window.
    fn due_snooze(
        &self,
        action: &StoredReminderAction,
        pass: &DuePass,
    ) -> Option<(ReminderKey, ReminderView)> {
        if action.action != "snooze" {
            return None;
        }
        // Dismissed in any Calendar holding the Event: every copy's
        // Snooze stays quiet.
        if self.actions.iter().any(|other| {
            other.action == "dismiss"
                && other.uid == action.uid
                && other.recurrence_id == action.recurrence_id
                && other.trigger_at == action.trigger_at
        }) {
            return None;
        }
        let until = action.snooze_until?;
        if until < pass.from.as_second() || second_at_or_after(until, pass.to) {
            return None;
        }
        let calendar = pass.calendars.get(&action.calendar)?;
        let local = self
            .events
            .iter()
            .find(|local| local.calendar == action.calendar && local.event.uid() == action.uid)?;
        let recurrence_id = action.recurrence_id.as_str();
        let trigger = Timestamp::from_second(action.trigger_at).ok()?;
        // A Snooze is an action on a Reminder: a trigger the current
        // policy no longer plans (its source silenced, its Calendar
        // Reminder changed) must not notify again. The action row stays,
        // so it also stays quiet.
        if !plans_at(
            local,
            recurrence_id,
            trigger,
            &self.display,
            calendar.reminder,
        ) || !calendar.wants(local, recurrence_id)
        {
            return None;
        }
        let span = reminder_span(local, recurrence_id, &self.display, pass.from, pass.to);
        let end = match span {
            Some((_, end)) => Some(end),
            None => local
                .event
                .times()
                .and_then(|(_, end)| Timestamp::from_second(end).ok()),
        };
        if end.is_some_and(|end| end <= pass.ended_by) {
            return None;
        }
        let key = (
            action.uid.clone(),
            (!recurrence_id.is_empty()).then(|| recurrence_id.to_owned()),
            action.trigger_at,
        );
        Some((key, action_view(local, action, span)))
    }

    /// The Reminder of a projected firing, when it is due.
    fn due_firing(
        &self,
        firing: &StoredReminderFiring,
        pass: &DuePass,
    ) -> Option<(ReminderKey, ReminderView)> {
        // The projection was queried for the source's whole window; this
        // pass may ask for a narrower one.
        if firing.trigger_at < pass.from.as_second()
            || second_at_or_after(firing.trigger_at, pass.to)
        {
            return None;
        }
        let calendar = pass.calendars.get(&firing.calendar)?;
        let local = self
            .events
            .iter()
            .find(|local| local.calendar == firing.calendar && local.href == firing.href)?;
        let recurrence_id = firing.recurrence_id.as_str();
        if firing.cancelled
            || !calendar.wants(local, recurrence_id)
            || held_back(
                &self.actions,
                &firing.uid,
                recurrence_id,
                firing.trigger_at,
                pass.to,
            )
            || firing
                .end_at
                .is_some_and(|end| end <= pass.ended_by.as_second())
        {
            return None;
        }
        let written = (!recurrence_id.is_empty()).then(|| recurrence_id.to_owned());
        let at = |seconds: i64| Timestamp::from_second(seconds).ok().map(instant_text);
        let view = ReminderView {
            calendar_id: firing.calendar.raw(),
            uid: firing.uid.clone(),
            recurrence_id: written.clone(),
            trigger_at: at(firing.trigger_at).unwrap_or_default(),
            title: firing.title.clone(),
            location: firing.location.clone(),
            meeting_url: local.event.meeting_url(recurrence_id),
            start_at: firing.start_at.and_then(at),
            end_at: firing.end_at.and_then(at),
        };
        Some(((firing.uid.clone(), written, firing.trigger_at), view))
    }

    /// Finds an Event's due Reminders by expanding it.
    fn expand_due(&self, local: &LocalEvent, pass: &DuePass, found: &mut OneCopyEach) {
        let Some(calendar) = pass.calendars.get(&local.calendar) else {
            return;
        };
        let reminders = local.event.reminders_with_calendar(
            pass.from..pass.to,
            &self.display,
            calendar.reminder,
        );
        for reminder in reminders {
            let uid = local.event.uid();
            let recurrence_id = reminder.recurrence_id.as_deref().unwrap_or("");
            let trigger_at = reminder.at.as_second();
            // A settled Reminder (shown, dismissed) needs no span: the
            // expansion below may walk the whole Series.
            if !calendar.wants(local, recurrence_id)
                || held_back(&self.actions, uid, recurrence_id, trigger_at, pass.to)
            {
                continue;
            }
            // One expansion per Reminder: `reminder_span` may walk the
            // whole Series, so asking it once and reusing the answer
            // keeps a long plan from expanding the same Event five times.
            let span = reminder_span(local, recurrence_id, &self.display, pass.from, pass.to);
            if span.is_some_and(|(_, end)| end <= pass.ended_by) {
                continue;
            }
            let view = ReminderView {
                calendar_id: local.calendar.raw(),
                uid: uid.to_owned(),
                recurrence_id: reminder.recurrence_id.clone(),
                trigger_at: instant_text(reminder.at),
                location: local.event.location(recurrence_id),
                meeting_url: local.event.meeting_url(recurrence_id),
                title: reminder.summary,
                start_at: span.map(|(start, _)| instant_text(start)),
                end_at: span.map(|(_, end)| instant_text(end)),
            };
            found.keep((uid.to_owned(), reminder.recurrence_id, trigger_at), view);
        }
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
                        Record::new(Level::Warn, Category::Reminder, Operation::REMINDER)
                            .with_error(&undo_err)
                            .field(Field::Flag("has_trigger", !reminder.trigger_at.is_empty()))
                            .emit();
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

/// An instant as the UI reads it, in whole seconds.
fn instant_text(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// The Reminder a recorded action names, as its notification showed it.
fn action_view(
    local: &LocalEvent,
    action: &StoredReminderAction,
    span: Option<(Timestamp, Timestamp)>,
) -> ReminderView {
    ReminderView {
        calendar_id: local.calendar.raw(),
        uid: action.uid.clone(),
        recurrence_id: (!action.recurrence_id.is_empty()).then(|| action.recurrence_id.clone()),
        trigger_at: Timestamp::from_second(action.trigger_at)
            .ok()
            .map(instant_text)
            .unwrap_or_default(),
        title: local
            .event
            .occurrence_summary(&action.recurrence_id)
            .unwrap_or(action.uid.clone()),
        location: local.event.location(action.recurrence_id.as_str()),
        meeting_url: local.event.meeting_url(&action.recurrence_id),
        start_at: span.map(|(start, _)| instant_text(start)),
        end_at: span.map(|(_, end)| instant_text(end)),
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
pub fn get_calendar_range(
    store: &Store,
    query: &CalendarRangeQuery,
) -> Result<CalendarRangeView, ApiError> {
    let display = display_zone(&query.display_zone)?;
    let window = range_window(&query.from_date, &query.to_date, &query.display_zone)?;

    let context = views::Context::of(store)?;
    let events: Vec<LocalEvent> = store
        .local_events_in(window.clone())?
        .into_iter()
        .filter(|local| query.calendar_ids.contains(&local.calendar.raw()))
        .collect();
    // The final sort keeps the answer in time order.
    let mut placed: Vec<(Timestamp, OccurrenceView)> =
        views::expand_events(&events, &context, &window, &display);
    placed.sort_by_key(|(at, _)| *at);
    Ok(CalendarRangeView {
        occurrences: placed.into_iter().map(|(_, view)| view).collect(),
    })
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
    let one = views::find_placed(&local, id, &display)
        .ok_or_else(|| ApiError::not_found("that Occurrence no longer exists"))?;
    let context = views::Context::of(store)?;
    let facts = context.facts(&local, &display);
    let me = context.me(local.calendar);
    let written = local.event.written_or_whole(one.recurrence_id.as_deref());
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
        && !local.event.occurrence_cancelled(&written)
        && organizer_blocks_scheduling(&people).is_none()
        && people
            .me(me)
            .is_some_and(|party| !asks_client_to_schedule(party));
    // What will actually fire: the Event's own Reminders, or its Read-only
    // Calendar's when it has none or the source's are silenced (#375). A
    // Disabled or Gone Calendar fires nothing, and neither does a cancelled
    // Occurrence or one the user declined.
    let stored = store.calendar(local.calendar)?;
    let declined = people.declined_by(me);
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
    let occurrence = views::view(&local, &one, &facts, &display);
    let invitation_changes = if occurrence.changed {
        let moved = invitation_changes::unseen(&local, &display);
        invitation_changes::describe(&local.event, &moved, &display)
    } else {
        Vec::new()
    };
    Ok(OccurrenceDetail {
        occurrence,
        calendar_name: context.calendar_name(local.calendar),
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
            is_me: party.is_me(me),
        }),
        attendees: people
            .attendees
            .iter()
            .map(|party| AttendeeView {
                email: party.email(),
                name: party.name.clone(),
                role: AttendeeRole::parse(party.role.as_deref()),
                partstat: views::partstat(party.partstat.as_deref()),
                delivery: DeliveryState::of(party.schedule_status.as_deref()),
                is_me: party.is_me(me),
            })
            .collect(),
        reply_state,
        reply_supported,
        reminders: local.event.reminder_offsets(&written),
        reminder_plan,
        recurrence: local.event.recurrence_view(one.recurrence_id.as_deref()),
        meeting_url: local.event.meeting_url(&written),
        conflict: conflict_on(store, &local)?,
        invitation_changes,
    })
}

/// The Conflict that holds up `local`, a Reply's aside: of a change to its
/// resource, or of the Move or Split that is still to create it.
fn conflict_on(store: &Store, local: &LocalEvent) -> Result<Option<ConflictView>, ApiError> {
    Ok(store.pending_changes()?.into_iter().find_map(|change| {
        let ChangeState::Conflict(reason) = change.state else {
            return None;
        };
        let intent = Intent::from_stored(&change.kind, &change.intent);
        let source = change.target.calendar == local.calendar;
        let shown = match &intent {
            Some(intent) if intent.is_reply() => false,
            Some(Intent::Move {
                calendar_id, href, ..
            }) => *calendar_id == local.calendar.raw() && *href == local.href,
            Some(Intent::Split { href, .. }) => {
                source && (*href == local.href || change.target.href == local.href)
            }
            _ => source && change.target.href == local.href,
        };
        shown.then_some(ConflictView {
            change_id: change.id.raw(),
            reason,
        })
    }))
}

/// The fields the popover (or a move) sets. Times are wall clock in the
/// Display zone, `YYYY-MM-DDTHH:MM`, or exact zoned endpoint objects;
/// `null` leaves a field as it is.
#[derive(specta::Type, Clone, Debug, Default, PartialEq, Eq, Deserialize)]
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
    /// Whether the Event blocks the user's time; `null` leaves it as it is.
    pub transparency: Option<EventTransparency>,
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
    /// Who to invite and who no longer; absent leaves the list as it is.
    #[serde(default)]
    pub attendees: Option<AttendeesEdit>,
}

/// [`create_event`]'s question: a timed Event in one Calendar.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Deserialize)]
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
    /// Whether the Event blocks the user's time; absent is busy, and
    /// written without a TRANSP line.
    #[serde(default)]
    pub transparency: Option<EventTransparency>,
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
    /// Everyone to invite; the user becomes the organizer.
    #[serde(default)]
    pub attendees: Vec<AttendeeInput>,
}

/// Creates a timed Event, written in UTC, and queues its push.
pub fn create_event(
    store: &mut Store,
    new: &NewEvent,
    display_zone: &str,
) -> Result<MutationResult, ApiError> {
    acting(store, |store| create(store, new, display_zone))
}

fn create(
    store: &mut Store,
    new: &NewEvent,
    display_zone: &str,
) -> Result<MutationResult, ApiError> {
    let display = self::display_zone(display_zone)?;
    if new.title.trim().is_empty() {
        return Err(ApiError::validation("a title can't be empty"));
    }
    if let Some(problem) = new.recurrence.as_ref().and_then(Recurrence::problem) {
        return Err(problem.into());
    }
    let days = new.all_day.then(|| all_day_span(new)).transpose()?;
    let mut changes = match days {
        Some(_) => all_day_changes(new)?,
        None => timed_changes(new, &display)?,
    };
    let start_day = match days {
        Some((start, _)) => Some(start.to_owned()),
        None => changes
            .times
            .and_then(|(start, _)| Timestamp::from_second(start).ok())
            .map(|at| at.to_zoned_datetime(display.clone()).date().to_string()),
    };
    refuse_early_end(new, start_day.as_deref())?;
    let calendar = store
        .all_calendars()?
        .into_iter()
        .find(|calendar| calendar.id.raw() == new.calendar_id)
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    writable(&calendar)?;
    let context = views::Context::of(store)?;
    (changes.organizer, changes.attendees) = attendees::edits(
        &AttendeesEdit {
            before: vec![],
            after: new.attendees.clone(),
        },
        None,
        &context.inviter(calendar.id),
    )?;
    let name = fresh_name();
    let uid = format!("{name}@tca");
    let href = format!("{}/{name}.ics", calendar.href.trim_end_matches('/'));
    let stamp = Timestamp::now().as_second();
    let raw = match days {
        Some((start, end)) => EventResource::compose_all_day(&uid, stamp, &changes, start, end),
        None => EventResource::compose(&uid, stamp, &changes, display_zone),
    }
    .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?;
    let change = pending::queue_create(store, calendar.id, &href, &raw).map_err(pending_error)?;
    undo::created(store, calendar.id, &raw, change);
    attendees::remember_invited(store, calendar.id, &changes.attendees);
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
                views::upserted_window(&context, &local, &display, around)
            })
            .unwrap_or_default()
    } else {
        views::upserted(store, &context, &id, &display)
    };
    Ok(MutationResult {
        upserted,
        removed: vec![],
        undo: None,
    })
}

/// The first day of a new All-day Event and the day after its last.
fn all_day_span(new: &NewEvent) -> Result<(&str, &str), ApiError> {
    let (TimeEdit::Wall(start), TimeEdit::Wall(end)) = (&new.start, &new.end) else {
        return Err(ApiError::validation(
            "an All-day Event needs DATE endpoints",
        ));
    };
    let parse_date = |text: &str| {
        text.parse::<Date>()
            .ok()
            .filter(|date| date.to_string() == text)
            .ok_or_else(|| ApiError::validation(format!("{text:?} is not a YYYY-MM-DD date")))
    };
    let (first, after) = (parse_date(start)?, parse_date(end)?);
    if after <= first {
        return Err(ApiError::validation(
            "an All-day Event's end must be after its start",
        ));
    }
    Ok((start, end))
}

/// What a new All-day Event says besides its days.
fn all_day_changes(new: &NewEvent) -> Result<Changes, ApiError> {
    Ok(Changes {
        summary: Some(new.title.trim().to_owned()),
        location: new.location.clone(),
        description: new
            .description
            .as_deref()
            .map(|description| description.trim().to_owned()),
        categories: categories_of(new.categories.as_deref())?,
        class: new.class,
        // A new Event is busy unless told otherwise, and busy is
        // written without a TRANSP line.
        transparency: new.transparency.filter(|it| it.is_free()),
        times: None,
        reminders: new.reminders.clone(),
        recurrence: new
            .recurrence
            .clone()
            .map(|rule| RecurrenceChange::Set { rule }),
        ..Changes::default()
    })
}

/// What a new timed Event says, its times included.
fn timed_changes(new: &NewEvent, display: &TimeZone) -> Result<Changes, ApiError> {
    changes_of(
        &EventFields {
            calendar_id: None,
            title: Some(new.title.clone()),
            location: new.location.clone(),
            description: new.description.clone(),
            categories: new.categories.clone(),
            class: new.class,
            transparency: new.transparency.filter(|it| it.is_free()),
            start: Some(new.start.clone()),
            end: Some(new.end.clone()),
            reminders: new.reminders.clone(),
            all_day: None,
            recurrence: new
                .recurrence
                .clone()
                .map(|rule| RecurrenceChange::Set { rule }),
            attendees: None,
        },
        display,
        false,
    )
}

/// Refuses a repeat that ends before `start_day`, the Event's first day on
/// its own clock: here, as validation, before composing (the seam refuses it
/// too, but that error would read as internal).
fn refuse_early_end(new: &NewEvent, start_day: Option<&str>) -> Result<(), ApiError> {
    let until = match new.recurrence.as_ref().map(|rule| &rule.end) {
        Some(RecurrenceEnd::Until { date }) => date.as_str(),
        _ => return Ok(()),
    };
    if start_day.is_some_and(|start_day| until < start_day) {
        return Err(
            ApiError::validation("the repeat can't end before it starts")
                .with_field(ErrorField::Until),
        );
    }
    Ok(())
}

/// Reads an `.ics` file and answers what it would import, writing nothing:
/// each Event's identity, title, kind and first Occurrence, and why anything
/// else is left out.
pub fn preview_ics_import(content: &[u8], display_zone: &str) -> Result<ImportPreview, ApiError> {
    import::preview(content, display_zone)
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
    import::apply(store, calendar_id, content, display_zone)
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
    acting(store, |store| {
        editing::update(store, id, fields, scope, display_zone)
    })
}

/// Runs a mutation and names the action it left in the history, if that can
/// be undone.
fn acting(
    store: &mut Store,
    act: impl FnOnce(&mut Store) -> Result<MutationResult, ApiError>,
) -> Result<MutationResult, ApiError> {
    let before = store.history().latest();
    let mut result = act(store)?;
    result.undo = store.history().reversible_since(before);
    Ok(result)
}

/// A free href for an Event named `base` in `calendar`: `base.ics` when
/// nothing holds it, else `base-2.ics`, `base-3.ics`, … as a create's
/// would be. A tombstone counts as held: a Pending change still owns it
/// until it settles.
pub(crate) fn free_href_in(
    store: &Store,
    calendar: CalendarId,
    base: &str,
) -> Result<String, ApiError> {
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
pub(crate) fn changes_of(
    fields: &EventFields,
    clock: &TimeZone,
    all_day: bool,
) -> Result<Changes, ApiError> {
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
        transparency: fields.transparency,
        times,
        reminders: fields.reminders.clone(),
        all_day: all_day && times.is_some(),
        kind: None,
        recurrence: fields.recurrence.clone(),
        organizer: None,
        attendees: vec![],
        event_uid: None,
    })
}

/// A name no other Event has: the time and a per-process random key.
pub(crate) fn fresh_name() -> String {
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
    acting(store, |store| delete(store, id, scope, display_zone))
}

fn delete(
    store: &mut Store,
    id: &OccurrenceId,
    scope: Scope,
    display_zone: &str,
) -> Result<MutationResult, ApiError> {
    let display = self::display_zone(display_zone)?;
    let context = views::Context::of(store)?;
    let local = editable(store, &context, id, scope, Write::Delete)?;
    let theirs = local.event.organized_by_another(context.me(local.calendar));
    if theirs && scope != Scope::All {
        // It is the organizer's Series: deleting part of it would rewrite
        // their Event, so the whole resource goes.
        return Err(ApiError::validation(
            "another organizer's meeting is deleted whole, not by Occurrence",
        ));
    }
    // A retained Override is deleted as its own component, never as the
    // former Primary beside it.
    let scope = card_scope(&local, id, scope, theirs);
    let around = views::find_placed(&local, id, &display)
        .and_then(|placed| match placed.occurrence.when {
            When::Timed { start, .. } => Some(start.as_second()),
            When::AllDay { .. } => None,
        })
        .or_else(|| local.event.times().map(|(start, _)| start))
        .unwrap_or(0);
    let target = whole(&local);
    match scope {
        Scope::All => {
            let change = pending::queue_delete(store, &target, theirs).map_err(pending_error)?;
            if theirs {
                undo::irreversible(store, ActionKind::DeleteInvitation, &local);
            } else {
                undo::deleted(store, &local, change);
            }
        }
        Scope::ThisOne => {
            let recurrence_id = id.recurrence_id.clone().unwrap_or_default();
            let change =
                pending::queue_exclude(store, &target, &recurrence_id).map_err(pending_error)?;
            undo::changed(store, ActionKind::Delete, &local, change);
        }
        Scope::ThisAndFollowing => {
            let recurrence_id = id.recurrence_id.clone().unwrap_or_default();
            let change =
                pending::queue_truncate(store, &target, &recurrence_id).map_err(pending_error)?;
            undo::changed(store, ActionKind::Delete, &local, change);
        }
    };
    // A suffix delete's surviving head comes back as replacements, so
    // earlier Occurrences don't depend on the reload to reappear.
    let upserted = match scope {
        Scope::ThisAndFollowing => find_event(store, id)
            .map(|fresh| views::upserted_window(&context, &fresh, &display, around))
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
        undo: None,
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
    let context = views::Context::of(store)?;
    let local = editable(store, &context, id, scope, Write::Reply)?;
    // An Override that stands alone is the whole Invitation the user has:
    // the answer goes to it, not to a Primary that isn't theirs.
    let scope = card_scope(&local, id, scope, false);
    let me = context.me(local.calendar);
    // The component this answer belongs on: "all" answers the Primary, "this
    // one" the Occurrence's Override (its lines as the resource writes them).
    let written = match scope {
        Scope::All => String::new(),
        _ => local.event.written_or_whole(id.recurrence_id.as_deref()),
    };
    refuse_cancelled(&local, &written)?;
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
    undo::irreversible(store, ActionKind::Reply, &local);
    Ok(MutationResult {
        upserted: views::upserted(store, &context, id, &display),
        removed: vec![],
        undo: None,
    })
}

/// A cancelled Invitation has nothing left to answer.
fn refuse_cancelled(local: &LocalEvent, written: &str) -> Result<(), ApiError> {
    if local.event.occurrence_cancelled(written) {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            "its organizer cancelled this Event, so there is nothing to answer",
        ));
    }
    Ok(())
}

/// Asks the server to send an attendee's Invitation again, after it
/// reported that the last one failed.
pub fn retry_invitation(
    store: &mut Store,
    id: &OccurrenceId,
    address: &str,
    display_zone: &str,
) -> Result<MutationResult, ApiError> {
    let display = self::display_zone(display_zone)?;
    let context = views::Context::of(store)?;
    let local = editable(store, &context, id, Scope::All, Write::Fields)?;
    let written = local.event.written_or_whole(id.recurrence_id.as_deref());
    if local.event.occurrence_cancelled(&written) {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            "this Event is cancelled, so there is no Invitation to send",
        ));
    }
    let people = local.event.people(&written);
    let failed = people.attendees.iter().any(|party| {
        party.email().eq_ignore_ascii_case(address)
            && DeliveryState::of(party.schedule_status.as_deref()) == Some(DeliveryState::Failed)
    });
    if !failed {
        return Err(ApiError::validation(
            "there is no failed Invitation to send again",
        ));
    }
    let changes = Changes {
        attendees: vec![AttendeeChange::Resend {
            address: address.to_owned(),
        }],
        ..Changes::default()
    };
    // An Override holds its own copy of the Invitation, and its own status.
    if local.event.has_override(&written) {
        pending::queue_override(store, &whole(&local), &written, changes)
    } else {
        pending::queue_edit(store, &whole(&local), changes)
    }
    .map_err(pending_error)?;
    Ok(MutationResult {
        upserted: views::upserted(store, &context, id, &display),
        removed: vec![],
        undo: None,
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
    let context = views::Context::of(store)?;
    let local = editable(store, &context, id, Scope::All, Write::Reply)?;
    let me = context.me(local.calendar);
    let written = local.event.written_or_whole(id.recurrence_id.as_deref());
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
        refuse_cancelled(&local, &change.target.recurrence_id)?;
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
            upserted: views::upserted(store, &context, id, &display),
            removed: vec![],
            undo: None,
        });
    }
    // Nothing waits: re-PUT the stored answer from the component that has it.
    // An Override must actually exist and carry the answer: `people` falls
    // back to the Primary, whose answer is not the Override's.
    let scoped = !written.is_empty()
        && local.event.has_override(&written)
        && local.event.people(&written).me(me).is_some_and(answered);
    let recurrence_id = if scoped { written } else { String::new() };
    refuse_cancelled(&local, &recurrence_id)?;
    let people = local.event.people(&recurrence_id);
    let mine = people.me(me).ok_or_else(|| {
        ApiError::new(
            ErrorKind::ReadOnly,
            "tca can't tell which attendee you are in this Account; \
             sync it or give it an email address",
        )
    })?;
    let answer = match views::partstat(mine.partstat.as_deref()) {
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
        upserted: views::upserted(store, &context, id, &display),
        removed: vec![],
        undo: None,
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
        views::partstat(party.partstat.as_deref()),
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
        pending::refuse_half_rejoined(store, &change).map_err(pending_error)?;
        pending::discard_change(store, change.id).map_err(pending_error)?;
    }
    undo::forget(store, change.id);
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
                // identity, as get_calendar_range hands it out.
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

/// Sets a Calendar's stored colour (the user picked it in the legend).
/// Colour is a local display preference: a read-only Calendar may be
/// recoloured, but a gone Calendar's colour can't change.
pub fn set_calendar_color(store: &Store, calendar_id: i64, color: &str) -> Result<(), ApiError> {
    preferences::set_calendar_color(store, calendar_id, color)
}

/// Every configured Category colour, as Accounts and the week view read it.
pub fn get_category_colors(store: &Store) -> Result<Vec<CategoryColorView>, ApiError> {
    preferences::get_category_colors(store)
}

/// Distinct Categories on stored Events, sorted case-insensitively.
pub fn list_known_categories(store: &Store) -> Result<Vec<String>, ApiError> {
    preferences::list_known_categories(store)
}

/// The people of the Calendar's Events that started by `now` (RFC 3339) and
/// those the user invited in it, the most recently met or invited first and
/// never the user. Only that Calendar's: empty when it is unknown or removed.
pub fn list_attendee_suggestions(
    store: &Store,
    calendar_id: i64,
    now: &str,
) -> Result<Vec<PersonSuggestion>, ApiError> {
    let now = now
        .parse::<Timestamp>()
        .map_err(|_| ApiError::validation(format!("{now:?} is not an RFC 3339 instant")))?;
    Ok(store
        .attendee_suggestions(CalendarId::from_raw(calendar_id), now)?
        .into_iter()
        .map(|person| PersonSuggestion {
            email: person.address,
            name: person.name,
        })
        .collect())
}

/// Every learned contact of every Calendar, also those only an Event still to
/// come names but never the user, by Calendar and then by name.
pub fn list_learned_contacts(store: &Store) -> Result<Vec<LearnedContactView>, ApiError> {
    Ok(store
        .learned_contacts(Timestamp::now())?
        .into_iter()
        .map(|contact| LearnedContactView {
            calendar_id: contact.calendar.raw(),
            calendar_name: contact.calendar_name,
            email: contact.address,
            name: contact.name,
            edited: contact.edited,
        })
        .collect())
}

/// Corrects the address and name of the contact a Calendar knows by `email`,
/// and pins it: nothing learned later changes it. A blank or `null` `name`
/// leaves it without one. Purely local, so any Calendar's contacts may be
/// edited, a Read-only one's too. One of the user's own addresses is refused.
/// Returns the contact as it is now.
pub fn edit_learned_contact(
    store: &Store,
    calendar_id: i64,
    email: &str,
    new_email: &str,
    name: Option<&str>,
) -> Result<LearnedContactView, ApiError> {
    let calendar = store
        .calendar(CalendarId::from_raw(calendar_id))?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    let edited = attendees::edited_contact(new_email, name)?;
    match store.edit_learned_contact(calendar.id, email, &edited)? {
        ContactEditOutcome::Saved => Ok(LearnedContactView {
            calendar_id,
            calendar_name: calendar.effective_name().to_owned(),
            email: edited.address,
            name: edited.name,
            edited: true,
        }),
        ContactEditOutcome::UnknownContact => Err(ApiError::not_found(format!(
            "{} has no learned contact {email}",
            calendar.effective_name()
        ))),
        ContactEditOutcome::AddressTaken => Err(ApiError::validation(format!(
            "{} already has a learned contact {}",
            calendar.effective_name(),
            edited.address
        ))),
        ContactEditOutcome::OwnAddress => Err(ApiError::validation(format!(
            "{} is your own address, so it can't be a learned contact",
            edited.address
        ))),
    }
}

/// Deletes the contact a Calendar knows by `email`, for good: only the user
/// inviting that address again brings it back. Purely local, so any
/// Calendar's contacts may be deleted, a Read-only one's too.
pub fn delete_learned_contact(
    store: &Store,
    calendar_id: i64,
    email: &str,
) -> Result<(), ApiError> {
    if store.delete_learned_contact(CalendarId::from_raw(calendar_id), email)? {
        return Ok(());
    }
    Err(ApiError::not_found(format!(
        "that Calendar has no learned contact {email}"
    )))
}

/// Sets a Category's local display colour, or clears it with `None`. The
/// colour never reaches the server: it is a display preference only.
pub fn set_category_color(
    store: &Store,
    name: &str,
    color: Option<String>,
) -> Result<(), ApiError> {
    preferences::set_category_color(store, name, color)
}

/// Hides a Calendar from the week view, or shows it again. Visibility is
/// view-only: sync, Reminders, search and the explicit Calendar pickers
/// ignore it; only the default Calendar for a new Event skips hidden ones.
/// A read-only Calendar may be hidden; a gone one can't change.
pub fn set_calendar_hidden(store: &Store, calendar_id: i64, hidden: bool) -> Result<(), ApiError> {
    preferences::set_calendar_hidden(store, calendar_id, hidden)
}

/// Switches a Calendar off (dormant) or back on. Independent of hidden;
/// a gone Calendar has no toggle.
pub fn set_calendar_disabled(
    store: &Store,
    calendar_id: i64,
    disabled: bool,
) -> Result<(), ApiError> {
    preferences::set_calendar_disabled(store, calendar_id, disabled)
}

/// Sets the local Display name shown instead of the server name. Trimmed;
/// empty clears the override. Stored beside colour/hidden, never written
/// to the server, and allowed on Disabled and Read-only Calendars.
pub fn set_calendar_display_name(
    store: &Store,
    calendar_id: i64,
    display_name: &str,
) -> Result<(), ApiError> {
    preferences::set_calendar_display_name(store, calendar_id, display_name)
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
    preferences::set_calendar_default_reminder(store, calendar_id, default_reminder)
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
    preferences::set_calendar_reminder(store, calendar_id, timed, all_day, silenced)
}

/// Marks one Calendar as the default for new Events (#238), replacing any
/// previous one. A local preference for the whole installation, never
/// written to the server; a gone Calendar can't become the default.
pub fn set_calendar_default(store: &Store, calendar_id: i64) -> Result<(), ApiError> {
    preferences::set_calendar_default(store, calendar_id)
}

/// Whether Reminder notifications should ask the desktop for a sound
/// (#554): on unless the user turned it off.
pub fn get_reminder_sound(store: &Store) -> Result<bool, ApiError> {
    preferences::get_reminder_sound(store)
}

/// Turns the sound Reminder notifications ask for on or off (#554): a local
/// preference of this installation, never written to a server.
pub fn set_reminder_sound(store: &Store, enabled: bool) -> Result<(), ApiError> {
    preferences::set_reminder_sound(store, enabled)
}

/// The interface's language preference (#750): System unless the user chose
/// one.
pub fn get_language(store: &Store) -> Result<LanguagePreference, ApiError> {
    preferences::get_language(store)
}

/// Chooses the interface's language (#750): a local preference of this
/// installation, never written to a server. It changes presentation only.
pub fn set_language(store: &Store, preference: LanguagePreference) -> Result<(), ApiError> {
    preferences::set_language(store, preference)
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
    let context = views::Context::of(store)?;
    Ok(store
        .all_calendars()?
        .into_iter()
        .map(|calendar| views::calendar_view(calendar, &context))
        .collect())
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

/// What a whole-Event write may change.
#[derive(Clone, Copy)]
pub(crate) enum Write {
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
pub(crate) fn editable(
    store: &Store,
    context: &views::Context,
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
    if id.recurrence_id.is_some() && views::find_placed(&local, id, &TimeZone::UTC).is_none() {
        return Err(ApiError::not_found("that Occurrence no longer exists"));
    }
    // Only an incoming Invitation is the user's to answer.
    if matches!(write, Write::Reply) && !context.is_invitation(&local) {
        return Err(ApiError::validation(
            "only an Invitation from someone else can be answered",
        ));
    }
    if local.event.organized_by_another(context.me(local.calendar)) {
        let may_change = match write {
            Write::Reminders => true,
            Write::Reply => true,
            // Without an address, the user can't be told from anybody else:
            // never guess whose meeting is deleted.
            Write::Delete if context.me(local.calendar).is_empty() => {
                return Err(ApiError::new(
                    ErrorKind::ReadOnly,
                    "tca can't tell which attendee you are in this Account; \
                     sync it or give it an email address",
                ));
            }
            // Also one that names the user nowhere, such as their own under
            // an address the server no longer lists.
            Write::Delete => true,
            Write::Fields => false,
        };
        if !may_change {
            return Err(ApiError::new(
                ErrorKind::ReadOnly,
                "only its organizer can change an Event with attendees",
            ));
        }
    }
    // Deleting stays possible: the user must be able to clear their own
    // Calendar, also where nobody else will hear of it.
    if context.unscheduled(&local) && !matches!(write, Write::Reminders | Write::Delete) {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            "this server has no CalDAV scheduling, so the attendees wouldn't hear of a change",
        ));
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
pub(crate) fn writable(calendar: &StoredCalendar) -> Result<(), ApiError> {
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
/// `stays_whole` keeps the resource together, as for an Invitation.
pub(crate) fn card_scope(
    local: &LocalEvent,
    id: &OccurrenceId,
    scope: Scope,
    stays_whole: bool,
) -> Scope {
    if !stays_whole && id.recurrence_id.is_some() && !local.event.is_series() {
        Scope::ThisOne
    } else {
        scope
    }
}

pub(crate) fn whole(local: &LocalEvent) -> Target {
    Target {
        calendar: local.calendar,
        href: local.href.clone(),
        recurrence_id: String::new(),
    }
}

pub(crate) fn pending_error(err: PendingError) -> ApiError {
    match err {
        PendingError::WrongState(why) => ApiError::validation(why),
        PendingError::InFlight => ApiError::new(ErrorKind::AlreadySynced, err.to_string()),
        other => ApiError::new(ErrorKind::Internal, other.to_string()),
    }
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
    if matches!(
        views::partstat(mine.partstat.as_deref()),
        Partstat::NeedsAction
    ) {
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_plain_error_carries_only_kind_and_message() {
        let error = ApiError::validation("a title can't be empty");
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            json!({"kind": "validation", "message": "a title can't be empty"})
        );
    }

    #[test]
    fn every_repeat_problem_names_its_field() {
        for (problem, field) in [
            (RecurrenceProblem::Interval, ErrorField::Interval),
            (RecurrenceProblem::Weekdays, ErrorField::Weekdays),
            (RecurrenceProblem::Count, ErrorField::Count),
            (RecurrenceProblem::Until, ErrorField::Until),
        ] {
            let error = ApiError::from(problem);
            assert_eq!(error.kind, ErrorKind::Validation);
            assert_eq!(error.field, Some(field));
            assert_eq!(
                serde_json::to_value(&error).unwrap()["field"],
                json!(match field {
                    ErrorField::Interval => "interval",
                    ErrorField::Weekdays => "weekdays",
                    ErrorField::Count => "count",
                    ErrorField::Until => "until",
                })
            );
        }
    }

    #[test]
    fn discovery_attempts_ride_as_tried() {
        let error = ApiError::validation("no calendar server was found")
            .with_tried(vec!["https://a".into()]);
        let value = serde_json::to_value(&error).unwrap();
        assert_eq!(value["tried"], json!(["https://a"]));
        assert!(value.get("field").is_none());
    }

    #[test]
    fn the_error_kinds_keep_their_wire_names() {
        assert_eq!(
            serde_json::to_value(ErrorKind::DoubleBooking).unwrap(),
            json!("doubleBooking")
        );
        assert_eq!(
            serde_json::to_value(ErrorKind::BookingUncertain).unwrap(),
            json!("bookingUncertain")
        );
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::{
        ical::{Party, People},
        store::{NewAccount, Store},
    };

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        (dir, store)
    }

    #[test]
    fn time_edits_read_zoned_and_wall_values_and_validate_pairs() {
        let from_string: TimeEdit = "2026-12-14T10:00".to_owned().into();
        assert_eq!(from_string, TimeEdit::Wall("2026-12-14T10:00".into()));
        let display = TimeZone::UTC;

        let err = changes_of(
            &EventFields {
                start: Some(TimeEdit::Wall("2026-12-14T10:00".into())),
                ..Default::default()
            },
            &display,
            false,
        )
        .unwrap_err();
        assert!(
            err.message.contains("a start needs an end"),
            "{}",
            err.message
        );

        let bad = ZonedTime {
            local: "2026-12-14T10:00:00".into(),
            zone_id: Some("UTC".into()),
            instant_utc: "not an instant".into(),
        };
        let err = changes_of(
            &EventFields {
                start: Some(TimeEdit::Zoned(bad.clone())),
                end: Some(TimeEdit::Zoned(bad.clone())),
                ..Default::default()
            },
            &display,
            false,
        )
        .unwrap_err();
        assert!(
            err.message.contains("not an RFC 3339 instant"),
            "{}",
            err.message
        );

        let err = changes_of(
            &EventFields {
                start: Some(TimeEdit::Zoned(bad)),
                end: Some(TimeEdit::Zoned(ZonedTime {
                    local: "2026-12-14T11:00:00".into(),
                    zone_id: Some("UTC".into()),
                    instant_utc: "2026-12-14T11:00:00Z".into(),
                })),
                ..Default::default()
            },
            &display,
            true,
        )
        .unwrap_err();
        assert!(err.message.contains("DATE endpoints"), "{}", err.message);

        let good = changes_of(
            &EventFields {
                start: Some(TimeEdit::Zoned(ZonedTime {
                    local: "2026-12-14T10:00:00".into(),
                    zone_id: Some("UTC".into()),
                    instant_utc: "2026-12-14T10:00:00Z".into(),
                })),
                end: Some(TimeEdit::Zoned(ZonedTime {
                    local: "2026-12-14T11:00:00".into(),
                    zone_id: Some("UTC".into()),
                    instant_utc: "2026-12-14T11:00:00Z".into(),
                })),
                ..Default::default()
            },
            &display,
            false,
        )
        .unwrap();
        assert!(good.times.is_some());
    }

    #[test]
    fn reminder_writes_validate_their_instants() {
        let (_dir, store) = store();
        let err = ReminderSource::read(&store, "bad", "2026-12-14T09:50:01Z", "UTC")
            .err()
            .unwrap();
        assert!(err.message.contains("bad from instant"), "{}", err.message);
        let err = ReminderSource::read(&store, "2026-12-14T09:49:59Z", "bad", "UTC")
            .err()
            .unwrap();
        assert!(err.message.contains("bad to instant"), "{}", err.message);

        let bad = "not an instant";
        assert!(
            snooze_reminder(&store, 1, "uid", None, bad, "2026-12-14T09:55:00Z")
                .unwrap_err()
                .message
                .contains("bad trigger instant")
        );
        assert!(
            snooze_reminder(&store, 1, "uid", None, "2026-12-14T09:50:00Z", bad)
                .unwrap_err()
                .message
                .contains("bad snooze instant")
        );
        assert!(
            mark_reminder_fired(&store, 1, "uid", None, bad, None)
                .unwrap_err()
                .message
                .contains("bad trigger instant")
        );
        assert!(
            dismiss_reminder(&store, 1, "uid", None, bad)
                .unwrap_err()
                .message
                .contains("bad trigger instant")
        );
    }

    #[test]
    fn reminder_still_planned_handles_missing_calendar_event_and_trigger() {
        let (_dir, store) = store();
        let reminder = ReminderView {
            calendar_id: 1,
            uid: "missing@tca".into(),
            recurrence_id: None,
            trigger_at: "2026-12-14T09:50:00Z".into(),
            title: "Missing".into(),
            location: None,
            meeting_url: None,
            start_at: None,
            end_at: None,
        };
        assert!(!reminder_still_planned(&store, &reminder, "UTC").unwrap());
    }

    #[test]
    fn a_newer_dismiss_keeps_its_record_when_a_firing_is_marked() {
        let (_dir, store) = store();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store.add_calendar(account, "/cal/", "Work").unwrap();
        let trigger = "2026-12-14T09:50:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        store
            .set_reminder_action(calendar, "a@tca", "", trigger, "dismiss", None)
            .unwrap();
        let marked = mark_fired_in(
            &store,
            calendar,
            "a@tca",
            None,
            "2026-12-14T09:50:00Z",
            None,
        )
        .unwrap();
        assert!(matches!(marked, Marked::Kept));
        assert_eq!(
            store
                .reminder_action(calendar, "a@tca", "", trigger)
                .unwrap()
                .unwrap()
                .action,
            "dismiss"
        );

        store
            .set_reminder_action(calendar, "b@tca", "", trigger, "fired", None)
            .unwrap();
        let marked = mark_fired_in(
            &store,
            calendar,
            "b@tca",
            None,
            "2026-12-14T09:50:00Z",
            None,
        )
        .unwrap();
        assert!(matches!(marked, Marked::Fired(Some(_))));
    }

    #[test]
    fn organizer_scheduling_blocks_and_party_answers_are_read() {
        let party = |agent: Option<&str>| Party {
            address: "mailto:chair@example.org".into(),
            name: None,
            role: None,
            partstat: None,
            schedule_status: None,
            schedule_agent: agent.map(str::to_owned),
        };
        let people = |agent| People {
            organizer: Some(party(agent)),
            attendees: vec![],
        };
        assert!(organizer_blocks_scheduling(&people(Some("NONE"))).is_some());
        assert!(organizer_blocks_scheduling(&people(Some("CLIENT"))).is_some());
        assert!(organizer_blocks_scheduling(&people(Some("SERVER"))).is_none());
        assert!(organizer_blocks_scheduling(&people(None)).is_none());

        let mut mine = party(None);
        mine.partstat = Some("ACCEPTED".into());
        assert!(answered(&mine));
        mine.partstat = Some("NEEDS-ACTION".into());
        assert!(!answered(&mine));
        mine.partstat = None;
        assert!(!answered(&mine));
    }
}

#[cfg(test)]
mod coverage_tests_more {
    use super::*;
    use crate::store::{CalendarId, NewAccount, Store, StoredReminderAction};

    const ALARMED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
        BEGIN:VEVENT\r\nUID:alarm@tca\r\nDTSTAMP:20261201T000000Z\r\n\
        DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Alarm\r\n\
        RRULE:FREQ=DAILY;COUNT=3\r\n\
        BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";

    fn alarmed_store() -> (tempfile::TempDir, Store, CalendarId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store.add_calendar(account, "/cal/", "Work").unwrap();
        store
            .record_server_copy(
                calendar,
                "/cal/alarm.ics",
                Some("\"1\""),
                ALARMED.as_bytes(),
            )
            .unwrap();
        (dir, store, calendar)
    }

    #[test]
    fn held_back_matches_only_its_own_reminder_and_known_actions() {
        let action = |kind: &str, snooze_until| StoredReminderAction {
            calendar: CalendarId::from_raw(1),
            uid: "a@tca".into(),
            recurrence_id: String::new(),
            trigger_at: 100,
            action: kind.into(),
            snooze_until,
        };
        let to: Timestamp = "2026-12-14T10:00:00Z".parse().unwrap();
        let at = to.as_second();
        assert!(held_back(&[action("dismiss", None)], "a@tca", "", 100, to));
        assert!(held_back(&[action("fired", None)], "a@tca", "", 100, to));
        assert!(held_back(
            &[action("snooze", Some(at + 1))],
            "a@tca",
            "",
            100,
            to
        ));
        assert!(!held_back(
            &[action("snooze", Some(at - 1))],
            "a@tca",
            "",
            100,
            to
        ));
        assert!(!held_back(&[action("other", None)], "a@tca", "", 100, to));
        assert!(!held_back(&[action("dismiss", None)], "b@tca", "", 100, to));
        assert!(!held_back(&[action("dismiss", None)], "a@tca", "", 101, to));
        assert!(!held_back(&[], "a@tca", "", 100, to));
    }

    #[test]
    fn categories_are_trimmed_deduplicated_and_refuse_controls() {
        assert_eq!(categories_of(None).unwrap(), None);
        assert_eq!(
            categories_of(Some(&[
                " Work ".into(),
                "".into(),
                "work".into(),
                "Private".into()
            ]))
            .unwrap(),
            Some(vec!["Work".to_owned(), "Private".to_owned()])
        );
        let err = categories_of(Some(&["Bad\nname".into()])).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
    }

    #[test]
    fn reminder_span_reads_a_series_occurrence_or_the_primary() {
        let (_dir, store, _calendar) = alarmed_store();
        let local = store
            .local_events()
            .unwrap()
            .into_iter()
            .next()
            .expect("the seeded Event");
        let to: Timestamp = "2026-12-14T10:00:00Z".parse().unwrap();
        let span = reminder_span(&local, "", &TimeZone::UTC, to, to).expect("its times");
        assert_eq!(
            span.0.as_second(),
            "2026-12-14T10:00:00Z"
                .parse::<Timestamp>()
                .unwrap()
                .as_second()
        );
        assert!(
            reminder_span(
                &local,
                "20261214T100000Z",
                &TimeZone::UTC,
                to,
                to + jiff::SignedDuration::from_hours(1),
            )
            .is_some()
        );
    }

    #[test]
    fn settling_marks_fired_and_undo_restores_and_reports_store_errors() {
        let (dir, store, _calendar) = alarmed_store();
        let source = ReminderSource::read(
            &store,
            "2026-12-14T09:49:00Z",
            "2026-12-14T09:52:00Z",
            "UTC",
        )
        .unwrap();
        let due = source.due().unwrap();
        assert_eq!(due.len(), 1);
        let settled = source.settle(&store, &due[0]).unwrap();
        assert!(!settled.replaced.is_empty());
        settled.undo(&store).unwrap();

        let settled = source.settle(&store, &due[0]).unwrap();
        rusqlite::Connection::open(dir.path().join("tca.db"))
            .unwrap()
            .execute_batch("DROP TABLE reminder_actions;")
            .unwrap();
        assert!(settled.undo(&store).is_err());
    }
}

#[cfg(test)]
mod coverage_tests_even_more {
    use super::*;
    use crate::store::{NewAccount, Store};

    const ALARMED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
        BEGIN:VEVENT\r\nUID:alarm@tca\r\nDTSTAMP:20261201T000000Z\r\n\
        DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Alarm\r\n\
        BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";

    fn setup() -> (tempfile::TempDir, Store, CalendarId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        store.set_account_scheduling(account, true).unwrap();
        let calendar = store.add_calendar(account, "/cal/", "Work").unwrap();
        (dir, store, calendar)
    }

    #[test]
    fn free_href_in_with_a_missing_calendar_is_not_found() {
        let (_dir, store, _calendar) = setup();
        let err = free_href_in(&store, CalendarId::from_raw(999), "new@tca").unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
    }

    #[test]
    fn reminder_span_handles_an_all_day_series_occurrence() {
        let (_dir, store, calendar) = setup();
        let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
            BEGIN:VEVENT\r\nUID:day@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART;VALUE=DATE:20261214\r\nDTEND;VALUE=DATE:20261215\r\n\
            RRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Days\r\nEND:VEVENT\r\n\
            END:VCALENDAR\r\n";
        store
            .record_server_copy(calendar, "/cal/day.ics", Some("\"1\""), raw.as_bytes())
            .unwrap();
        let local = store.local_events().unwrap().pop().unwrap();
        let to: Timestamp = "2026-12-14T10:00:00Z".parse().unwrap();
        let span =
            reminder_span(&local, "20261215", &TimeZone::UTC, to, to).expect("the second day");
        assert_eq!(
            span.0.as_second(),
            "2026-12-15T00:00:00Z"
                .parse::<Timestamp>()
                .unwrap()
                .as_second()
        );
        assert!(
            reminder_span(&local, "20261220", &TimeZone::UTC, to, to).is_none(),
            "an Occurrence the rule does not generate has no span"
        );
    }

    #[test]
    fn a_broken_projection_is_logged_and_the_canonical_plan_is_used() {
        let (dir, store, calendar) = setup();
        store
            .record_server_copy(
                calendar,
                "/cal/alarm.ics",
                Some("\"1\""),
                ALARMED.as_bytes(),
            )
            .unwrap();
        rusqlite::Connection::open(dir.path().join("tca.db"))
            .unwrap()
            .execute_batch("DROP TABLE reminder_firings; DROP TABLE reminder_projection_state;")
            .unwrap();
        let (source, records) = crate::logging::capture(|| {
            ReminderSource::read(
                &store,
                "2026-12-14T09:49:00Z",
                "2026-12-14T09:52:00Z",
                "UTC",
            )
            .unwrap()
        });
        assert!(records.iter().any(|record| record.level == Level::Warn));
        assert_eq!(source.due().unwrap().len(), 1);
    }

    #[test]
    fn a_snooze_action_without_an_until_instant_is_skipped() {
        let (_dir, store, calendar) = setup();
        store
            .record_server_copy(
                calendar,
                "/cal/alarm.ics",
                Some("\"1\""),
                ALARMED.as_bytes(),
            )
            .unwrap();
        let trigger = "2026-12-14T09:50:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        store
            .set_reminder_action(calendar, "alarm@tca", "", trigger, "snooze", None)
            .unwrap();
        let source = ReminderSource::read(
            &store,
            "2026-12-14T09:49:00Z",
            "2026-12-14T09:52:00Z",
            "UTC",
        )
        .unwrap();
        // The untimed Snooze is not delivered, but the ordinary firing stands.
        assert_eq!(source.due().unwrap().len(), 1);
    }

    #[test]
    fn a_reverted_change_lists_as_reverted() {
        let (_dir, mut store, calendar) = setup();
        let change =
            crate::pending::queue_create(&mut store, calendar, "/cal/new.ics", ALARMED.as_bytes())
                .unwrap();
        store.mark_reverted(change).unwrap();
        let listed = list_pending_changes(&store).unwrap();
        assert_eq!(listed[0].state, "reverted");
        assert_eq!(listed[0].conflict_reason, None);
    }

    #[test]
    fn a_reply_from_an_attendee_whose_client_schedules_is_refused() {
        let (_dir, mut store, calendar) = setup();
        let raw = ALARMED
            .replace(
                "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n",
                "",
            )
            .replace(
                "UID:alarm@tca\r\n",
                "UID:alarm@tca\r\n\
                ORGANIZER:mailto:chair@example.org\r\n\
                ATTENDEE;PARTSTAT=NEEDS-ACTION;SCHEDULE-AGENT=CLIENT:mailto:me@example.org\r\n",
            );
        store
            .record_server_copy(calendar, "/cal/invite.ics", Some("\"1\""), raw.as_bytes())
            .unwrap();
        let id = OccurrenceId {
            calendar_id: calendar.raw(),
            uid: "alarm@tca".into(),
            recurrence_id: None,
        };
        let err = reply_event(&mut store, &id, Partstat::Accepted, Scope::All, "UTC").unwrap_err();
        assert_eq!(err.kind, ErrorKind::ReadOnly);
        assert!(
            err.message.contains("asks the calendar client"),
            "{}",
            err.message
        );
    }

    #[test]
    fn a_declined_invitation_is_not_still_planned() {
        let (_dir, store, calendar) = setup();
        let raw = ALARMED.replace(
            "UID:alarm@tca\r\n",
            "UID:alarm@tca\r\n\
             ORGANIZER:mailto:chair@example.org\r\n\
             ATTENDEE;PARTSTAT=DECLINED:mailto:me@example.org\r\n",
        );
        store
            .record_server_copy(calendar, "/cal/alarm.ics", Some("\"1\""), raw.as_bytes())
            .unwrap();
        let reminder = ReminderView {
            calendar_id: calendar.raw(),
            uid: "alarm@tca".into(),
            recurrence_id: None,
            trigger_at: "2026-12-14T09:50:00Z".into(),
            title: "Alarm".into(),
            location: None,
            meeting_url: None,
            start_at: None,
            end_at: None,
        };
        assert!(!reminder_still_planned(&store, &reminder, "UTC").unwrap());
    }

    #[test]
    fn answer_stored_handles_a_missing_server_copy() {
        let (_dir, mut store, calendar) = setup();
        let raw = ALARMED.replace(
            "UID:alarm@tca\r\n",
            "UID:alarm@tca\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.org\r\n",
        );
        store
            .record_local_copy(calendar, "/cal/alarm.ics", raw.as_bytes())
            .unwrap();
        let local = store.local_events().unwrap().pop().unwrap();
        assert!(answer_stored(&store, &local, "mailto:me@example.org", "ACCEPTED", "").unwrap());
        store.remove_resource(calendar, "/cal/alarm.ics").unwrap();
        // A missing copy is not an error, just not stored.
        assert!(!answer_stored(&store, &local, "mailto:me@example.org", "ACCEPTED", "").unwrap());
    }
}
