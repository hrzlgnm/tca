// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The iCalendar seam (ADR 0003): the only code that sees the `ical-rs`
//! crate. Everything it exposes speaks tca's domain (Event, Series,
//! Override, Occurrence, Reminder), never crate types.
//!
//! A resource's raw bytes are canonical (ADR 0006); everything here is
//! derived from them, and an edit yields new bytes that differ from the old
//! only in the lines it touches.

mod moved;
mod patch;

pub use moved::Moved;
pub(crate) use moved::reach;

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fmt,
    ops::Range,
};

use ical::{
    alarm::{IcalAlarmFiring, IcalAlarms},
    component::{IcalComponent, IcalComponentKind, IcalComponentName},
    prop::{
        IcalPropKind, IcalPropName, description::DESCRIPTION, location::LOCATION,
        recurrence_id::RECURRENCE_ID, summary::SUMMARY,
    },
    recur::{
        IcalRecurDateTime, IcalRecurFreq, IcalRecurRule, IcalRecurSkip, IcalRecurWeekday,
        instant::{IcalRecurInstant, IcalRecurTimeline},
        set::{IcalRecurOverride, IcalRecurSet},
    },
    tree::{
        cst::{IcalCst, IcalItem},
        line::IcalLine,
        param::{
            cn::CN, lens::IcalParamLens, partstat::PARTSTAT, role::ROLE, rsvp::RSVP,
            schedule_agent::SCHEDULE_AGENT, schedule_force_send::SCHEDULE_FORCE_SEND,
            schedule_status::SCHEDULE_STATUS, tzid::TZID,
        },
    },
    tz::IcalTz,
    tzdb,
    value::IcalValue,
};
use jiff::{
    SignedDuration, Timestamp,
    civil::{Date, DateTime},
    tz::TimeZone,
};
use serde::{Deserialize, Serialize};

pub use patch::{Clash, Patch};

/// How far a wall clock may read from UTC, and then some: the crate walks
/// Floating and All-day times as if on UTC, so its window is widened by this
/// before they are placed in the Display zone.
const CLOCK_SLACK: SignedDuration = SignedDuration::from_hours(48);

/// One CalDAV calendar object resource holding an Event: a one-off Event, or
/// a Series with its Overrides, all sharing one UID.
#[derive(Clone, Debug)]
pub struct EventResource {
    cst: IcalCst<'static>,
    uid: String,
}

/// One concrete instance of an Event in time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Occurrence {
    pub when: When,
    pub summary: String,
    /// Whether an Override placed it, rather than the Series' rule.
    pub overridden: bool,
}

/// An Occurrence with what addresses it across the core ↔ UI seam and the
/// clock its times were written on (ADR 0007).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub occurrence: Occurrence,
    /// The Occurrence's identity as a RECURRENCE-ID names it, told on the
    /// Series' clock (`20261214T090000`, `…Z` for a UTC Series, a bare
    /// date for an All-day one); `None` for a one-off Event.
    pub recurrence_id: Option<String>,
    /// The zone the Event's times are written in: its TZID verbatim, or
    /// `UTC`. `None` for Floating and All-day times, which belong to no zone.
    pub zone: Option<String>,
    /// Start and end on the wall clock they were written on: the Event's
    /// zone, UTC, or the floating clock. `None` for All-day Occurrences.
    /// An Override is read on its Series' clock.
    pub local: Option<(DateTime, DateTime)>,
}

/// A coarse bound on an Event's Occurrences: none starts before `first`,
/// and none ends after `last` (`None`: no bound known). Unix seconds with a
/// wide safety margin, so a search may skip an Event whose span misses its
/// window without expanding it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchSpan {
    pub first: i64,
    pub last: Option<i64>,
}

impl SearchSpan {
    /// No bound known: the Event may have an Occurrence anywhere.
    pub const UNBOUNDED: Self = Self {
        first: i64::MIN,
        last: None,
    };

    /// Whether an Occurrence could overlap `window`.
    pub fn overlaps(&self, window: &Range<Timestamp>) -> bool {
        self.first < window.end.as_second()
            && self.last.is_none_or(|last| last > window.start.as_second())
    }
}

/// Someone an Event names: its organizer or an attendee, with the
/// scheduling parameters their line carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Party {
    /// The calendar address as the resource writes it (`mailto:…`).
    pub address: String,
    /// The `CN` parameter.
    pub name: Option<String>,
    /// The `ROLE` parameter, as written.
    pub role: Option<String>,
    /// The `PARTSTAT` parameter, as written.
    pub partstat: Option<String>,
    /// The `SCHEDULE-STATUS` parameter (RFC 6638): how the server's
    /// delivery of the last scheduling message to this party went.
    pub schedule_status: Option<String>,
    /// The `SCHEDULE-AGENT` parameter (RFC 6638): `SERVER` (or absent) lets
    /// the server deliver scheduling messages, `CLIENT` asks the calendar
    /// client to send them itself, `NONE` sends none at all.
    pub schedule_agent: Option<String>,
}

/// A calendar address without its `mailto:`.
pub(crate) fn bare_address(text: &str) -> &str {
    match text.get(..7) {
        Some(scheme) if scheme.eq_ignore_ascii_case("mailto:") => &text[7..],
        _ => text,
    }
}

impl Party {
    /// The calendar address without its `mailto:`.
    fn address(&self) -> &str {
        bare_address(&self.address)
    }

    /// The calendar address without its `mailto:`, for display.
    pub fn email(&self) -> String {
        self.address().to_owned()
    }

    /// Whether this party is any of the user's addresses `me`:
    /// `mailto:` and case aside.
    pub fn is_me(&self, me: &[String]) -> bool {
        let mine = self.address();
        me.iter()
            .any(|one| bare_address(one).eq_ignore_ascii_case(mine))
    }
}

/// An Occurrence's organizer and attendees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct People {
    pub organizer: Option<Party>,
    pub attendees: Vec<Party>,
}

impl People {
    /// The attendee who is any of the user's addresses `me`.
    pub fn me(&self, me: &[String]) -> Option<&Party> {
        self.attendees.iter().find(|party| party.is_me(me))
    }

    /// Whether the user, by any of the addresses `me`, declined.
    pub fn declined_by(&self, me: &[String]) -> bool {
        self.attendees.iter().any(|party| {
            party.is_me(me)
                && party
                    .partstat
                    .as_deref()
                    .is_some_and(|partstat| partstat.eq_ignore_ascii_case("DECLINED"))
        })
    }
}

/// An alert the user asked to receive at a set time before an Occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reminder {
    pub at: Timestamp,
    /// The summary of the Occurrence it is for.
    pub summary: String,
    /// The occurrence identity on the Series clock.
    pub recurrence_id: Option<String>,
    /// Dismissed acknowledgement instant, if recorded by the alarm.
    pub acknowledged: Option<Timestamp>,
}

/// One Reminder that will fire for an Occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlannedReminder {
    /// Minutes before the start, or relative to an All-day Occurrence's
    /// midnight.
    pub minutes: i64,
    /// It comes from the Calendar, not the Event's own VALARM.
    pub from_calendar: bool,
}

/// A Read-only Calendar's own Reminder (issue #375): a Reminder kept on this
/// machine that the Calendar gives its Events, never written to the source.
/// Offsets are minutes before an Occurrence's start, or relative to an
/// All-day Occurrence's midnight in the event editor's encoding (so `-540`
/// is on the day at 09:00 and `900` is 1 day before at 09:00).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CalendarReminder {
    /// For timed Events; `None` is off.
    pub timed: Option<i64>,
    /// For All-day Events; `None` is off.
    pub all_day: Option<i64>,
    /// The source's own VALARMs are dropped from the plan.
    pub silenced: bool,
}

impl CalendarReminder {
    /// The offset for an Occurrence of this kind, if one is set.
    pub fn offset_for(&self, all_day: bool) -> Option<i64> {
        if all_day { self.all_day } else { self.timed }
    }

    /// Whether any offset is set: the only way it can produce a firing.
    pub fn is_set(&self) -> bool {
        self.timed.is_some() || self.all_day.is_some()
    }
}

impl EventResource {
    /// Relative Reminder offsets in minutes for the named occurrence.
    pub fn reminder_offsets(&self, recurrence_id: &str) -> Vec<i64> {
        let mut offsets = Vec::new();
        let component = self
            .vevents()
            .find(|event| {
                let written = prop_line(event, "RECURRENCE-ID")
                    .map(|line| line.raw_value_str().trim_end_matches('Z').to_owned());
                match written {
                    None => recurrence_id.is_empty(),
                    Some(written) => written == recurrence_id.trim_end_matches('Z'),
                }
            })
            // A generated Occurrence has no Override: the Primary's alarms
            // are the ones that fire for it.
            .or_else(|| self.primary());
        let Some(component) = component else {
            return offsets;
        };
        // An alarm may be relative to the Occurrence's end: offsets are
        // reported from the start, so its length shifts them.
        let length = match (civil_of(component, "DTSTART"), civil_of(component, "DTEND")) {
            (Some(start), Some(end)) => (end.seconds() - start.seconds()) / 60,
            _ => 0,
        };
        for item in &component.items {
            let IcalItem::Component(alarm) = item else {
                continue;
            };
            if !alarm
                .begin
                .as_ref()
                .is_some_and(|begin| begin.raw_value_str().eq_ignore_ascii_case("VALARM"))
            {
                continue;
            }
            if let Some(action) = prop_line(alarm, "ACTION") {
                let value = action.raw_value_str();
                if !value.eq_ignore_ascii_case("DISPLAY") && !value.eq_ignore_ascii_case("AUDIO") {
                    continue;
                }
            }
            let Some(trigger) = prop_line(alarm, "TRIGGER") else {
                continue;
            };
            let text = trigger.raw_value_str();
            if let Some(offset) = parse_relative_trigger(&text) {
                let from_end = trigger.params.iter().any(|param| {
                    param.name.get().eq_ignore_ascii_case("RELATED")
                        && param
                            .values
                            .iter()
                            .any(|value| value.get().eq_ignore_ascii_case("END"))
                });
                offsets.push(if from_end { offset - length } else { offset });
            }
        }
        offsets.sort_unstable();
        offsets
    }

    /// Whether the named Occurrence has STATUS:CANCELLED: its Override's
    /// own, or, with no Override, the Primary's, which cancels the whole
    /// Series (RFC 5545 §3.8.1.11).
    pub fn occurrence_cancelled(&self, recurrence_id: &str) -> bool {
        let wanted = recurrence_id.trim_end_matches('Z');
        let mut primary = false;
        for event in self.vevents() {
            let cancelled = prop_line(event, "STATUS")
                .is_some_and(|line| line.raw_value_str().eq_ignore_ascii_case("CANCELLED"));
            match prop_line(event, "RECURRENCE-ID") {
                None => primary = cancelled,
                Some(line) if !wanted.is_empty() => {
                    if line.raw_value_str().trim_end_matches('Z') == wanted {
                        return cancelled;
                    }
                }
                Some(_) => {}
            }
        }
        primary
    }
}

/// A change to an Event. Applied to a Series it changes the Series' own
/// properties: its Overrides keep theirs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    SetSummary(String),
    /// The user's edit of an Event's own fields, from the popover or a
    /// move: each field given replaces what the Primary writes.
    Update(Changes),
    /// An edit of one Occurrence of a Series ("this one"): the fields
    /// land on the Occurrence's Override, created from the Primary when
    /// it has none yet, `recurrence_id` naming the Occurrence as
    /// [`Placed::recurrence_id`] tells it.
    Occurrence {
        recurrence_id: String,
        changes: Changes,
    },
    /// A Reply: the participation status on the attendee's own line. The
    /// address is the `mailto:` value as the resource writes it.
    /// `recurrence_id` scopes the Reply to one Occurrence's Override
    /// (empty = the Series as a whole, the Primary's line). `resend` asks
    /// for the REPLY to be delivered again even though `partstat` is
    /// already stored (RFC 6638 §3.2.7): it is a delivery instruction,
    /// not a change, so applying the edit changes no bytes for it.
    SetPartstat {
        attendee: String,
        partstat: String,
        recurrence_id: String,
        resend: bool,
        /// The UID of the Event the user answered, as the UI knew it. The
        /// href is a transport address a server may reuse for another
        /// Invitation, so a replay checks the copy still carries this UID
        /// before applying the answer. Empty on payloads queued before it
        /// was carried: unverifiable, and replayed against the href alone.
        uid: String,
    },
}

/// An Event's class, as the iCalendar `CLASS` property states it. An
/// absent property is `Public`; a value tca does not know is
/// `Confidential`, the non-public catch-all, rather than being assumed
/// public.
#[derive(specta::Type, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventClass {
    #[default]
    Public,
    Private,
    Confidential,
}

impl EventClass {
    /// Reads a written `CLASS` value, case aside. Anything unrecognised
    /// is `Confidential`: it is not known to be public.
    pub fn parse(value: &str) -> Self {
        let value = value.trim();
        if value.eq_ignore_ascii_case("PUBLIC") {
            Self::Public
        } else if value.eq_ignore_ascii_case("PRIVATE") {
            Self::Private
        } else {
            Self::Confidential
        }
    }

    /// The iCalendar value written for it.
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::Public => "PUBLIC",
            Self::Private => "PRIVATE",
            Self::Confidential => "CONFIDENTIAL",
        }
    }
}

/// Whether an Event blocks the user's time, as the iCalendar `TRANSP`
/// property states it. An absent property is [`Busy`](Self::Busy); a value
/// tca does not know is Busy too, the standard's default (RFC 5545
/// §3.8.2.7).
#[derive(specta::Type, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventTransparency {
    #[default]
    Busy,
    Free,
}

impl EventTransparency {
    /// Reads a written `TRANSP` value, case aside. Only `TRANSPARENT` is
    /// free; anything else, absent included, is busy.
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some(value) if value.trim().eq_ignore_ascii_case("TRANSPARENT") => Self::Free,
            _ => Self::Busy,
        }
    }

    /// The iCalendar value written for it.
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::Busy => "OPAQUE",
            Self::Free => "TRANSPARENT",
        }
    }

    pub fn is_free(self) -> bool {
        self == Self::Free
    }
}

/// A simple repeat rule, as the popover edits it. The core writes it as an
/// `RRULE`; the UI never spells one itself.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recurrence {
    pub freq: RecurrenceFrequency,
    /// Every how many periods: 1 to 99.
    #[serde(default = "one")]
    pub interval: u32,
    /// Weekly only: ISO weekdays, 1 = Monday to 7 = Sunday. Absent repeats
    /// on the start's weekday.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekdays: Option<Vec<u8>>,
    pub end: RecurrenceEnd,
}

fn one() -> u32 {
    1
}

/// Why a repeat rule can't be written: which part of the rule is wrong.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecurrenceProblem {
    Interval,
    Weekdays,
    Count,
    Until,
}

impl RecurrenceProblem {
    /// The refusal in plain words, for the user.
    pub fn message(self) -> &'static str {
        match self {
            Self::Interval => "a repeat interval is between 1 and 99",
            Self::Weekdays => {
                "a weekly repeat needs at least one weekday, 1 (Monday) to 7 (Sunday)"
            }
            Self::Count => "a repeat count is between 1 and 999",
            Self::Until => "the repeat's end is not a YYYY-MM-DD date",
        }
    }
}

impl Recurrence {
    /// Why this rule can't be written, if it can't.
    pub fn problem(&self) -> Option<RecurrenceProblem> {
        if !(1..=99).contains(&self.interval) {
            return Some(RecurrenceProblem::Interval);
        }
        match &self.end {
            RecurrenceEnd::Never => {}
            RecurrenceEnd::Count { count } if !(1..=999).contains(count) => {
                return Some(RecurrenceProblem::Count);
            }
            RecurrenceEnd::Count { .. } => {}
            RecurrenceEnd::Until { date } => {
                if date
                    .parse::<Date>()
                    .map(|parsed| parsed.to_string() != *date)
                    .unwrap_or(true)
                {
                    return Some(RecurrenceProblem::Until);
                }
            }
        }
        match &self.weekdays {
            None => {}
            Some(days) if self.freq != RecurrenceFrequency::Weekly => {
                return Some(RecurrenceProblem::Weekdays);
            }
            Some(days) if days.is_empty() => {
                return Some(RecurrenceProblem::Weekdays);
            }
            Some(days) if days.iter().any(|day| !(1..=7).contains(day)) => {
                return Some(RecurrenceProblem::Weekdays);
            }
            Some(_) => {}
        }
        None
    }
}

/// How often a [`Recurrence`] repeats.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecurrenceFrequency {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl RecurrenceFrequency {
    fn as_ical(self) -> &'static str {
        match self {
            Self::Daily => "DAILY",
            Self::Weekly => "WEEKLY",
            Self::Monthly => "MONTHLY",
            Self::Yearly => "YEARLY",
        }
    }
}

/// When a [`Recurrence`] stops.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RecurrenceEnd {
    Never,
    Count {
        count: u32,
    },
    /// The last day, inclusive, `YYYY-MM-DD`.
    Until {
        date: String,
    },
}

/// A repeat rule change: set one (replacing any rule, extra dates and
/// exclusions), or remove them.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum RecurrenceChange {
    Set { rule: Recurrence },
    Remove,
}

/// How an Event repeats, as the popover reads it back.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecurrenceView {
    /// Which of the three shapes the repeat takes.
    pub kind: RecurrenceKind,
    /// The structured rule, when the Primary has exactly one rule the
    /// editor can represent and no extra dates or exclusions.
    pub rule: Option<Recurrence>,
    /// A human sentence for whatever the Primary writes, always present.
    pub summary: String,
    /// The days a weekly save resolves an untouched weekday list to, for
    /// each Edit scope; `None` only without a start.
    pub effective_weekdays: Option<EffectiveWeekdays>,
}

/// The three shapes a repeat reads as.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RecurrenceKind {
    /// Nothing repeats.
    None,
    /// One rule the editor can represent exactly.
    Editable,
    /// Anything else the Primary writes: shown by its summary.
    Custom,
}

/// The days a weekly save with no weekday list resolves to, per Edit scope.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveWeekdays {
    /// Scope "all": the rule's named weekdays, else the Primary start's day.
    pub all: Vec<u8>,
    /// Scope "this and following": the rule's named weekdays, else this
    /// Occurrence's day.
    pub this_and_following: Vec<u8>,
}

/// Fields an [`Edit::Update`] replaces; `None` leaves one as written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub summary: Option<String>,
    /// Empty removes the location.
    pub location: Option<String>,
    /// Empty removes the description.
    pub description: Option<String>,
    /// The Event's CATEGORIES: `Some(list)` replaces every CATEGORIES line
    /// with one canonical line, or removes them all when the list is empty.
    pub categories: Option<Vec<String>>,
    /// The Event's CLASS, written explicitly (a `Public` clears a
    /// non-public value by writing `CLASS:PUBLIC`).
    pub class: Option<EventClass>,
    /// Whether the Event blocks the user's time (`TRANSP`). `Free` writes
    /// `TRANSP:TRANSPARENT`; `Busy` writes `TRANSP:OPAQUE` explicitly, so
    /// an Override does not fall back to a free Series.
    pub transparency: Option<EventTransparency>,
    /// Start and end as instants (Unix seconds), written back on each
    /// line's own clock.
    pub times: Option<(i64, i64)>,
    /// Relative Reminder offsets in minutes. `None` leaves VALARMs unchanged.
    pub reminders: Option<Vec<i64>>,
    /// The endpoints are All-day dates represented as UTC midnights.
    pub all_day: bool,
    /// Switches a single Event's endpoints to another kind before
    /// `times` are written: needs `times`, and `all_day` to match.
    pub kind: Option<Kind>,
    /// The repeat rule to write on the Primary, replacing any rule, extra
    /// dates and exclusions, or to remove them.
    pub recurrence: Option<RecurrenceChange>,
    /// The user's address, written as the ORGANIZER of a copy that has none:
    /// what makes an Event with attendees a meeting of theirs.
    pub organizer: Option<String>,
    /// Attendee edits, applied in order; empty leaves the list as written.
    pub attendees: Vec<AttendeeChange>,
    /// The UID of the Event whose attendees change, recorded when the edit is
    /// queued: they must never be invited to another one at the same href.
    pub event_uid: Option<String>,
}

impl Changes {
    /// Whether this invites somebody.
    fn invites(&self) -> bool {
        self.attendees
            .iter()
            .any(|change| matches!(change, AttendeeChange::Add { .. }))
    }

    /// Whether attendees get to see any of it: a change of only the user's
    /// own Reminders or Categories is no update of the meeting, nor is
    /// sending the same Invitation again.
    fn updates_meeting(&self) -> bool {
        let resends = |change: &AttendeeChange| matches!(change, AttendeeChange::Resend { .. });
        let own = Self {
            categories: self.categories.clone(),
            reminders: self.reminders.clone(),
            all_day: self.all_day,
            // The user's own mark, like Reminders and Categories: on its
            // own it raises no SEQUENCE.
            transparency: self.transparency,
            event_uid: self.event_uid.clone(),
            attendees: if self.attendees.iter().all(resends) {
                self.attendees.clone()
            } else {
                vec![]
            },
            ..Self::default()
        };
        *self != own
    }
}

/// How an attendee takes part (the `ROLE` parameter).
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttendeeRole {
    Chair,
    Required,
    Optional,
    /// Copied for information only.
    Informed,
}

impl AttendeeRole {
    fn as_ical(self) -> &'static str {
        match self {
            Self::Chair => "CHAIR",
            Self::Required => "REQ-PARTICIPANT",
            Self::Optional => "OPT-PARTICIPANT",
            Self::Informed => "NON-PARTICIPANT",
        }
    }

    /// Reads a `ROLE` as written; an absent or unknown one is required
    /// (RFC 5545 §3.2.16).
    pub fn parse(text: Option<&str>) -> Self {
        [Self::Chair, Self::Optional, Self::Informed]
            .into_iter()
            .find(|role| text.is_some_and(|text| role.as_ical().eq_ignore_ascii_case(text)))
            .unwrap_or(Self::Required)
    }
}

/// One edit of the attendee list, replayed over whatever list the copy has
/// (ADR 0005). Attendees it does not name keep their line as written, and an
/// edit that already stands changes nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "camelCase")]
pub enum AttendeeChange {
    Add {
        address: String,
        name: Option<String>,
        role: AttendeeRole,
    },
    Remove {
        address: String,
    },
    /// Sets the given fields; `None` leaves one as written.
    Update {
        address: String,
        name: Option<String>,
        role: Option<AttendeeRole>,
    },
    /// Asks the server to send the Invitation again, although nothing about
    /// the meeting changed (RFC 6638 §7.2).
    Resend {
        address: String,
    },
}

impl Changes {
    /// Whether this sets the Reminders and nothing else: those are the
    /// user's own, whoever organizes the Event.
    pub(crate) fn only_reminders(&self) -> bool {
        self.reminders.is_some()
            && *self
                == Self {
                    reminders: self.reminders.clone(),
                    ..Self::default()
                }
    }
}

/// The kind of endpoints a [`Changes::kind`] switch writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// DATE values with an exclusive DTEND.
    AllDay,
    /// Date-times on this IANA zone, with a VTIMEZONE defining it.
    Timed(String),
}

/// The Primary's fields before an "all" edit, so the change can reach the
/// Overrides that still mirror them.
struct BeforeEdit {
    summary: Option<String>,
    location: Option<String>,
    description: Option<String>,
    categories: Vec<String>,
    /// The Primary's CLASS exactly as written, case and all: propagation
    /// compares written values, not the parsed display fallback.
    class: Option<String>,
    /// The Primary's TRANSP exactly as written, or none when it writes
    /// none (busy): propagation compares written values.
    transparency: Option<String>,
    times: Option<(i64, i64)>,
}

impl BeforeEdit {
    fn of(event: &EventResource) -> Self {
        let primary = event.primary();
        let written = |name: &str| primary.and_then(|primary| written_value(primary, name));
        Self {
            summary: written("SUMMARY"),
            location: written("LOCATION"),
            description: primary.and_then(own_description),
            categories: primary.map(categories_in).unwrap_or_default(),
            class: written("CLASS"),
            transparency: written("TRANSP"),
            times: if event.is_series() {
                event.times()
            } else {
                None
            },
        }
    }
}

/// How far an "all" edit moves a Series, in elapsed seconds and in civil
/// seconds on the Series' clock: the rule and its UNTIL, RDATEs and EXDATEs
/// work by civil time, so identities move by the civil shift even across a
/// DST transition, where elapsed-seconds arithmetic would land an hour off.
struct SeriesShift {
    clock: Clock,
    was_duration: i64,
    duration_delta: i64,
    civil_start_delta: i64,
    was_civil_duration: i64,
    civil_duration_delta: i64,
    /// Days the start moves by on the Series' clock.
    days: i64,
}

/// Why an [`Edit`] could not be applied. The bytes are then left alone: a
/// change that cannot apply is the caller's Conflict to raise, never a
/// half-applied resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The attendee the Reply answers is no longer in the Event.
    AttendeeGone,
    /// New times for an Event whose start is a date (All-day) or on a
    /// clock the resource does not define.
    NotTimed,
    /// An Occurrence-scoped edit or exclusion of an Event that is not a
    /// Series: there is no Occurrence to scope to.
    NotSeries,
    /// The Occurrence no longer stands (excluded meanwhile): an edit
    /// scoped to it must not resurrect it with a fresh Override.
    OccurrenceGone,
    /// A time shift this Series' rule shape cannot be translated
    /// through (an ordinal BYDAY with a day-moving shift).
    UnsupportedRuleShift,
    /// A zoned Series cannot express a second-pass DTSTART in local time.
    UnrepresentableSeriesStart,
    /// Only a single Event switches between timed and All-day: a Series'
    /// RECURRENCE-IDs, EXDATEs and UNTIL would have to switch with it.
    SeriesKindChange,
    /// The repeat rule cannot be written: a bound is out of range, or a
    /// weekday is not one.
    BadRecurrence,
    /// The repeat's chosen end falls before the Event starts.
    RecurrenceBeforeStart,
    /// A repeat rule belongs to the Series' Primary, never to one
    /// Occurrence's Override.
    RecurrenceOnOccurrence,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AttendeeGone => f.write_str("the attendee this Reply answers is gone"),
            Self::NotTimed => f.write_str("the Event's times can't be rewritten"),
            Self::NotSeries => f.write_str("that Event is not a Series"),
            Self::OccurrenceGone => f.write_str("that Occurrence no longer exists"),
            Self::UnsupportedRuleShift => f.write_str(
                "moving this Series across days isn't supported for its recurrence rule",
            ),
            Self::UnrepresentableSeriesStart => {
                f.write_str("a Series cannot start on the second pass of a repeated hour")
            }
            Self::SeriesKindChange => {
                f.write_str("a Series can't switch between timed and All-day")
            }
            Self::BadRecurrence => f.write_str("that repeat rule can't be written"),
            Self::RecurrenceBeforeStart => f.write_str("the repeat can't end before it starts"),
            Self::RecurrenceOnOccurrence => {
                f.write_str("a repeat rule belongs to the whole Series, not one Occurrence")
            }
        }
    }
}

impl std::error::Error for EditError {}

/// Why a Series cannot be cut in two at an Occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitError {
    /// The Event has no recurrence rule: a one-off Event cannot be cut.
    NotSeries,
    /// The cut text is not a date or date-time.
    BadCut,
    /// The cut names no Occurrence the Series generates.
    CutGone,
    /// The Series' DTSTART names a time zone no VTIMEZONE defines and
    /// the database does not know: partitioning by it would mean
    /// treating it as floating time, which it is not.
    UnresolvedZone,
}

impl fmt::Display for SplitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSeries => f.write_str("the Event is not a Series"),
            Self::BadCut => f.write_str("the cut is not a readable date or date-time"),
            Self::CutGone => f.write_str("the cut names no Occurrence of the Series"),
            Self::UnresolvedZone => f.write_str("the Series' time zone is not defined"),
        }
    }
}

impl std::error::Error for SplitError {}

/// When an Occurrence happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// A span of time. Floating times are already placed in the Display zone.
    Timed { start: Timestamp, end: Timestamp },
    /// Whole dates, the same in every zone; `end` is exclusive.
    AllDay { start: Date, end: Date },
}

impl EventResource {
    /// Parses a resource's raw bytes.
    pub fn parse(raw: impl AsRef<[u8]>) -> Result<Self, ParseError> {
        let cst = IcalCst::parse(raw.as_ref()).map_err(|err| ParseError(err.to_string()))?;
        let uid = {
            let cal = cst.decode();
            let mut uids = events(&cal.components).map(|event| text(event, IcalPropKind::Uid));
            let uid = uids
                .next()
                .ok_or_else(|| ParseError("no VEVENT".into()))?
                .ok_or_else(|| ParseError("a VEVENT without a UID".into()))?
                .to_owned();
            if uids.any(|other| other != Some(uid.as_str())) {
                return Err(ParseError("VEVENTs with different UIDs".into()));
            }
            // RFC 4791 4.1: one Primary per resource, the rest Overrides.
            let primaries = events(&cal.components)
                .filter(|event| !is_override(event))
                .count();
            if primaries > 1 {
                return Err(ParseError(
                    "more than one VEVENT without a RECURRENCE-ID".into(),
                ));
            }
            uid
        };
        Ok(Self {
            cst: cst.into_static(),
            uid,
        })
    }

    /// The UID the Primary and every Override in the resource share.
    pub fn uid(&self) -> &str {
        &self.uid
    }

    /// The resource's bytes: exactly the parsed ones, unless an edit changed
    /// the lines it touched.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.cst.to_bytes()
    }

    /// The Event's Occurrences that overlap `window`, in time order. Floating
    /// times happen at their clock time in `display`, the Display zone.
    pub fn occurrences(&self, window: Range<Timestamp>, display: &TimeZone) -> Vec<Occurrence> {
        self.placed(window, display)
            .into_iter()
            .map(|placed| placed.occurrence)
            .collect()
    }

    /// [`EventResource::occurrences`], each with its identity and the clock
    /// its times were written on.
    pub fn placed(&self, window: Range<Timestamp>, display: &TimeZone) -> Vec<Placed> {
        if !self.search_span().overlaps(&window) {
            return Vec::new();
        }
        let series = self.is_series();
        let cal = self.cst.decode();
        let zones = tzdb::zones(&cal.components, through_year(&window));
        let timeline = IcalRecurTimeline::of_uid(&cal.components, &self.uid, &zones);
        let summaries = Summaries::of(&cal.components, &timeline, &zones);

        let from = window
            .start
            .saturating_sub(CLOCK_SLACK)
            .unwrap_or(Timestamp::MIN);
        let until = window
            .end
            .saturating_add(CLOCK_SLACK)
            .unwrap_or(Timestamp::MAX);
        // The crate yields Occurrences in identity order, which an Override
        // moving one past its neighbours breaks: sort by start.
        let set_zone = timeline.set().zone.clone();
        let series_zone = match &set_zone {
            ical::recur::set::IcalRecurZone::Tz(id) => zones.iter().find(|zone| &zone.id == id),
            _ => None,
        };
        let mut placed: Vec<_> = timeline
            .expand(from.as_second(), until.as_second())
            .filter_map(|instant| {
                // While the Primary still repeats, an Override shows only
                // when its rule generates its identity. With the repeat
                // gone, every Override is kept as an Event of its own.
                if series && instant.over && !self.generated_by_rules(instant.id) {
                    return None;
                }
                let when = when_of(&instant, display)?;
                let (start, end) = span(when, display)?;
                overlaps(start, end, &window).then(|| {
                    let occurrence = Occurrence {
                        when,
                        summary: summaries.summary(instant.over.then_some(instant.id)),
                        overridden: instant.over,
                    };
                    let (zone, local) = written_clock(&instant, &set_zone, series_zone);
                    let recurrence_id = (series || instant.over)
                        .then(|| recurrence_text(instant.id, instant.date, &set_zone));
                    (
                        start,
                        Placed {
                            occurrence,
                            recurrence_id,
                            zone,
                            local,
                        },
                    )
                })
            })
            .collect();
        placed.sort_by_key(|(start, _)| *start);
        placed.into_iter().map(|(_, placed)| placed).collect()
    }

    /// Whether the Event is a Series: its Primary has a recurrence rule or
    /// RDATEs.
    pub fn is_series(&self) -> bool {
        self.primary()
            .is_some_and(|primary| !has_recurrence_id(primary) && is_series(primary))
    }

    /// Whether any VEVENT component carries a VALARM: the cheap test for
    /// whether Reminder expansion can produce anything at all.
    pub fn has_alarms(&self) -> bool {
        self.vevents().any(|event| {
            event.items.iter().any(
                |item| matches!(item, IcalItem::Component(child) if is_component(child, "VALARM")),
            )
        })
    }

    /// A coarse bound on this Event's Occurrences for searching, read from
    /// the Primary's civil values without a zone database or expansion.
    /// Conservative: an Override, COUNT, DURATION or unreadable value only
    /// widens it. Two days of margin covers every zone offset and a DST step.
    pub fn search_span(&self) -> SearchSpan {
        const MARGIN: i64 = 2 * 86_400;
        let Some(primary) = self.primary() else {
            return SearchSpan::UNBOUNDED;
        };
        if self.vevents().any(has_recurrence_id) {
            return SearchSpan::UNBOUNDED;
        }
        let Some(start) = civil_of(primary, "DTSTART") else {
            return SearchSpan::UNBOUNDED;
        };
        let start = start.seconds();
        let length = match civil_of(primary, "DTEND") {
            Some(end) => (end.seconds() - start).max(0),
            // A DURATION is not read here: a day's fallback could cut a
            // longer Event short, so no bound is claimed.
            None if prop_line(primary, "DURATION").is_some() => return SearchSpan::UNBOUNDED,
            None => 86_400,
        };
        let mut first = start.saturating_sub(MARGIN);
        let mut last = Some(start.saturating_add(length).saturating_add(MARGIN));
        for item in &primary.items {
            let IcalItem::Prop(line) = item else {
                continue;
            };
            let name = line.name.get();
            if name.eq_ignore_ascii_case("RDATE") {
                // A whole local date, read as midnight: a day wide plus the
                // margin covers any time and zone it is written in.
                for value in line.raw_value_str().split(',') {
                    let value = value.trim();
                    let (start, period) = match value.split_once('/') {
                        Some((start, period)) => (start, Some(period)),
                        None => (value, None),
                    };
                    let Some(date) = start.get(..8) else {
                        return SearchSpan::UNBOUNDED;
                    };
                    let Ok(date) = IcalRecurDateTime::parse(date) else {
                        return SearchSpan::UNBOUNDED;
                    };
                    let at = date.seconds();
                    first = first.min(at.saturating_sub(MARGIN));
                    // A period names its own end, which can be far past the
                    // Primary's length; only a bare date is a day wide.
                    let end = match period {
                        Some(period) if period.starts_with(['P', 'p']) => {
                            let Ok(span) = period.parse::<jiff::Span>() else {
                                return SearchSpan::UNBOUNDED;
                            };
                            // Months and years need a date to resolve; no
                            // bound is claimed rather than guessing short.
                            if span.get_months() != 0 || span.get_years() != 0 {
                                return SearchSpan::UNBOUNDED;
                            }
                            at.saturating_add(span_total_seconds(&span))
                        }
                        Some(period) => {
                            let Some(end) = period.get(..8) else {
                                return SearchSpan::UNBOUNDED;
                            };
                            let Ok(end) = IcalRecurDateTime::parse(end) else {
                                return SearchSpan::UNBOUNDED;
                            };
                            end.seconds().saturating_add(86_400)
                        }
                        None => at.saturating_add(86_400).saturating_add(length),
                    };
                    last = last.map(|seen| seen.max(end.saturating_add(MARGIN)));
                }
            } else if name.eq_ignore_ascii_case("RRULE") {
                match rrule_until(&line.raw_value_str()) {
                    Ok(Some(at)) => {
                        let end = at.as_second().saturating_add(length).saturating_add(MARGIN);
                        last = last.map(|seen| seen.max(end));
                    }
                    // A rule without a certain upper bound has no last.
                    Ok(None) | Err(()) => last = None,
                }
            }
        }
        SearchSpan { first, last }
    }

    /// How the Primary repeats: the structured rule when it is exactly one
    /// the editor can represent (no extra dates or exclusions), and always
    /// a readable summary. `at` is the viewed Occurrence's recurrence
    /// identity, so the weekly days each Edit scope would use can be
    /// resolved: the Primary's for "all", the series cut there for "this
    /// and following".
    pub fn recurrence_view(&self, at: Option<&str>) -> RecurrenceView {
        let no_repeat = |effective_weekdays| RecurrenceView {
            kind: RecurrenceKind::None,
            rule: None,
            summary: NO_REPEAT.into(),
            effective_weekdays,
        };
        let Some(primary) = self.primary() else {
            return no_repeat(None);
        };
        let clock = self.clock_through(None).ok();
        let start = civil_of(primary, "DTSTART");
        // The days a weekly save resolves an untouched list to, per scope:
        // the Primary's for "all", the cut's for "this and following" (a
        // repeat change re-anchors the tail there). A rule already naming
        // its weekdays keeps them for both; any other rule, or none, gets
        // the day each scope's DTSTART carries, since switching to weekly
        // starts from the scope's day.
        let start_weekday = start.map(iso_weekday);
        let cut_weekday = match (at, clock.as_ref()) {
            (Some(at), Some(clock)) => identity_of(at, None, clock).map(iso_weekday),
            _ => start_weekday,
        };
        let effective = |named: Option<Vec<u8>>| {
            start_weekday.map(|start| EffectiveWeekdays {
                all: named.clone().unwrap_or_else(|| vec![start]),
                this_and_following: named.unwrap_or_else(|| vec![cut_weekday.unwrap_or(start)]),
            })
        };
        let mut rules: Vec<(String, Option<IcalRecurRule>)> = Vec::new();
        let (mut rdates, mut exdates) = (0usize, 0usize);
        for item in &primary.items {
            let IcalItem::Prop(line) = item else { continue };
            let name = line.name.get();
            if name.eq_ignore_ascii_case("RRULE") {
                let raw = line.raw_value_str().into_owned();
                let parsed = IcalRecurRule::parse(&raw).ok();
                rules.push((raw, parsed));
            } else if is_recurrence_prop(name) {
                if name.eq_ignore_ascii_case("RDATE") {
                    rdates += line.value.decode_list().len();
                } else {
                    exdates += line.value.decode_list().len();
                }
            }
        }
        if rules.is_empty() && rdates == 0 && exdates == 0 {
            return no_repeat(effective(None));
        }
        let editable = match (&rules[..], clock.as_ref()) {
            ([(raw, Some(rule))], Some(clock)) if rdates == 0 && exdates == 0 => {
                start.and_then(|start| editable_rule(rule, start, clock, until_is_utc(raw)))
            }
            _ => None,
        };
        let mut summary = rules
            .iter()
            .map(|(raw, rule)| match rule {
                Some(rule) => describe_rule(rule, start, clock.as_ref(), until_is_utc(raw)),
                None => custom_repeat(raw),
            })
            .collect::<Vec<_>>()
            .join("; ");
        if summary.is_empty() {
            // RDATE/EXDATE alone: still a sentence, not a fragment.
            summary = NO_RULE.into();
        }
        let mut add = |text: String| {
            if !summary.is_empty() {
                summary.push_str(", ");
            }
            summary.push_str(&text);
        };
        if rdates > 0 {
            add(format!(
                "plus {rdates} extra date{}",
                if rdates == 1 { "" } else { "s" }
            ));
        }
        if exdates > 0 {
            add(format!("{exdates} excluded"));
        }
        let kind = match &editable {
            Some(_) => RecurrenceKind::Editable,
            None => RecurrenceKind::Custom,
        };
        let named = editable.as_ref().and_then(|rule| {
            (rule.freq == RecurrenceFrequency::Weekly)
                .then(|| rule.weekdays.clone())
                .flatten()
        });
        RecurrenceView {
            kind,
            rule: editable,
            summary,
            effective_weekdays: effective(named),
        }
    }

    /// The RECURRENCE-ID as written of the Occurrence `identity` names;
    /// empty, for the whole Event, when it names none.
    pub(crate) fn written_or_whole(&self, identity: Option<&str>) -> String {
        identity
            .and_then(|identity| self.written_recurrence_id(identity))
            .unwrap_or_default()
    }

    /// The RECURRENCE-ID text this resource writes for the Occurrence an
    /// identity names (as [`Placed::recurrence_id`] gives it, on the
    /// Series' clock). Servers spell it their own way, such as SOGo in UTC,
    /// so an existing Override is matched by the instant it names, never
    /// by its text. An Occurrence without an Override is written as its
    /// identity. A resource without a Primary (an Invitation to single
    /// Occurrences) has no Series' clock: its identities are its
    /// RECURRENCE-IDs as written, less a UTC `Z`. `None` when the identity
    /// can't be read on the Series' clock.
    pub fn written_recurrence_id(&self, identity: &str) -> Option<String> {
        if self.primary().is_none() {
            let bare = |text: &str| {
                text.trim()
                    .trim_end_matches(['Z', 'z'])
                    .to_ascii_uppercase()
            };
            let wanted = bare(identity);
            let written = self.vevents().find_map(|event| {
                prop_line(event, "RECURRENCE-ID")
                    .map(|line| line.raw_value_str().trim().to_owned())
                    .filter(|written| bare(written) == wanted)
            });
            return Some(written.unwrap_or_else(|| identity.to_owned()));
        }
        let year = identity
            .get(..4)
            .and_then(|digits| digits.parse::<i32>().ok());
        let clock = self.clock_through(year).ok()?;
        let wanted = cut_identity(identity, &clock)?;
        for event in self.vevents() {
            let Some(line) = prop_line(event, "RECURRENCE-ID") else {
                continue;
            };
            let tzid = line.param::<TZID>();
            if identity_of(&line.raw_value_str(), tzid.as_deref(), &clock) == Some(wanted) {
                return Some(line.raw_value_str().trim().to_owned());
            }
        }
        Some(identity.to_owned())
    }

    /// Whether any property line carries a `SCHEDULE-STATUS` parameter: the
    /// server's own delivery report, never text that merely says so.
    pub fn has_schedule_status(&self) -> bool {
        let cal = self.cst.decode();
        events(&cal.components).any(|event| {
            event.props.iter().any(|prop| {
                prop.params
                    .iter()
                    .any(|param| matches!(param, ical::param::IcalParam::ScheduleStatus(_)))
            })
        })
    }

    /// Whether an Override component names `recurrence_id` as written.
    pub fn has_override(&self, recurrence_id: &str) -> bool {
        self.vevents().any(|event| {
            prop_line(event, "RECURRENCE-ID").is_some_and(|line| {
                line.raw_value_str()
                    .trim()
                    .eq_ignore_ascii_case(recurrence_id.trim())
            })
        })
    }

    /// The identity (as [`Placed::recurrence_id`] gives it) of the
    /// Occurrence a RECURRENCE-ID value names as written: the reverse of
    /// [`EventResource::written_recurrence_id`]. A value that can't be told
    /// on the Series' clock comes back as written.
    pub fn recurrence_identity(&self, written: &str) -> Option<String> {
        let year = written
            .get(..4)
            .and_then(|digits| digits.parse::<i32>().ok());
        let Ok(clock) = self.clock_through(year) else {
            return Some(written.to_owned());
        };
        // The line's own TZID says which clock its value is on.
        let tzid = self.vevents().find_map(|event| {
            prop_line(event, "RECURRENCE-ID")
                .filter(|line| {
                    line.raw_value_str()
                        .trim()
                        .eq_ignore_ascii_case(written.trim())
                })
                .and_then(|line| line.param::<TZID>().map(Cow::into_owned))
        });
        identity_of(written, tzid.as_deref(), &clock).map(|id| identity_text(id, &clock))
    }

    /// The organizer and attendees of the Occurrence `recurrence_id` names
    /// (its Override's lines when it has one), or of the whole Event when
    /// it is empty.
    pub fn people(&self, recurrence_id: &str) -> People {
        let component = self.occurrence(recurrence_id);
        // A resource holding only Overrides (an Invitation to one
        // Occurrence) has no Primary: its first Override stands in.
        component
            .or_else(|| self.primary())
            .or_else(|| self.vevents().next())
            .map(people_in)
            .unwrap_or_default()
    }

    /// The Reminders that fire inside `window`, in time order. Floating and
    /// All-day Occurrences count from their clock time in `display`, the
    /// Display zone.
    ///
    /// An Override the Primary's current rule no longer generates is hidden
    /// from the calendar (see [`placed`](Self::placed)), and it fires no
    /// Reminder either: a Reminder must not name an Occurrence nobody can
    /// see.
    ///
    /// A Display zone without an IANA name (a bare offset) cannot be handed
    /// to the crate, so such Occurrences then count as if on UTC.
    pub fn reminders(&self, window: Range<Timestamp>, display: &TimeZone) -> Vec<Reminder> {
        self.reminders_inner(window, display, false)
            .into_iter()
            .map(|clocked| clocked.reminder)
            .collect()
    }

    /// [`EventResource::reminders`], each with the wall clock it was told on
    /// when it follows a Floating or All-day Occurrence: the projection stores
    /// that instead of a zone-bound instant, so a Display-zone change needs no
    /// rebuild (#328). A firing on a fixed clock keeps an instant and carries
    /// `None`.
    pub fn reminders_clocked(
        &self,
        window: Range<Timestamp>,
        display: &TimeZone,
    ) -> Vec<ClockedReminder> {
        self.reminders_inner(window, display, true)
    }

    /// [`EventResource::reminders`] with `calendar`'s Calendar Reminder
    /// standing in: it applies only to an Event with no VALARM of its own,
    /// or to every Event when the source's Reminders are silenced (#375).
    pub fn reminders_with_calendar(
        &self,
        window: Range<Timestamp>,
        display: &TimeZone,
        calendar: CalendarReminder,
    ) -> Vec<Reminder> {
        self.reminders_with_calendar_inner(window, display, calendar, false)
            .into_iter()
            .map(|clocked| clocked.reminder)
            .collect()
    }

    /// [`EventResource::reminders_with_calendar`], each with the wall clock
    /// it follows when it does (see [`EventResource::reminders_clocked`]).
    pub fn reminders_with_calendar_clocked(
        &self,
        window: Range<Timestamp>,
        display: &TimeZone,
        calendar: CalendarReminder,
    ) -> Vec<ClockedReminder> {
        self.reminders_with_calendar_inner(window, display, calendar, true)
    }

    fn reminders_with_calendar_inner(
        &self,
        window: Range<Timestamp>,
        display: &TimeZone,
        calendar: CalendarReminder,
        clocks: bool,
    ) -> Vec<ClockedReminder> {
        let has_alarms = self.has_alarms();
        // The source's own Reminders win while they exist and are not
        // silenced: the Calendar Reminder is only a fallback then.
        if has_alarms && !calendar.silenced {
            return self.reminders_inner(window, display, clocks);
        }
        let mut found = if calendar.silenced {
            Vec::new()
        } else {
            self.reminders_inner(window.clone(), display, clocks)
        };
        if !calendar.is_set() {
            return found;
        }
        found.extend(self.calendar_reminder_firings(&window, display, calendar, clocks));
        found.sort_by_key(|clocked| clocked.reminder.at);
        found
    }

    /// What will fire for the Occurrence `recurrence_id` names, in minutes
    /// and in order: the Event's own Reminders, or its Calendar's when it has
    /// none (or the source's are silenced). One rule for details and plans.
    pub fn reminder_plan(
        &self,
        recurrence_id: &str,
        all_day: bool,
        calendar: CalendarReminder,
    ) -> Vec<PlannedReminder> {
        let mut plan = Vec::new();
        if !calendar.silenced {
            plan.extend(
                self.reminder_offsets(recurrence_id)
                    .into_iter()
                    .map(|minutes| PlannedReminder {
                        minutes,
                        from_calendar: false,
                    }),
            );
        }
        if (calendar.silenced || !self.has_alarms())
            && let Some(minutes) = calendar.offset_for(all_day)
        {
            plan.push(PlannedReminder {
                minutes,
                from_calendar: true,
            });
        }
        plan.sort_by_key(|one| one.minutes);
        plan
    }

    /// One firing per Occurrence in reach of `window`, for the Calendar
    /// Reminder of its kind. A trigger can precede its Occurrence by up to
    /// 366 days, so the Occurrences are expanded that much wider.
    fn calendar_reminder_firings(
        &self,
        window: &Range<Timestamp>,
        display: &TimeZone,
        calendar: CalendarReminder,
        clocks: bool,
    ) -> Vec<ClockedReminder> {
        // A trigger can precede its Occurrence by up to 366 days, and a wall
        // clock can add a zone offset on top: expand that much wider.
        let reach = SignedDuration::from_secs(366 * 86_400 + CLOCK_SLACK.as_secs());
        let span_from = window.start.saturating_sub(reach).unwrap_or(Timestamp::MIN);
        let span_to = window.end.saturating_add(reach).unwrap_or(Timestamp::MAX);
        // Wall firings are kept widened, as the source's are: a zone change
        // at query time may move them into the window.
        let slack = CLOCK_SLACK.as_secs();
        let wide_from = window.start.as_second().saturating_sub(slack);
        let wide_to = window.end.as_second().saturating_add(slack);
        let mut found = Vec::new();
        for one in self.placed(span_from..span_to, display) {
            let all_day = matches!(one.occurrence.when, When::AllDay { .. });
            let Some(offset) = calendar.offset_for(all_day) else {
                continue;
            };
            let Some((start, _)) = span(one.occurrence.when, display) else {
                continue;
            };
            let wall_start = match one.occurrence.when {
                When::AllDay { start, .. } => wall_date(start),
                When::Timed { .. } if one.zone.is_none() => {
                    one.local.and_then(|(start, _)| wall_seconds(start))
                }
                _ => None,
            };
            let (at, wall) = match wall_start {
                Some(wall_start) => {
                    let wall = wall_start.saturating_sub(offset.saturating_mul(60));
                    let Some(at) =
                        resolve_wall(display, wall).and_then(|at| Timestamp::from_second(at).ok())
                    else {
                        continue;
                    };
                    (at, Some(wall))
                }
                None => {
                    let at = start.as_second().saturating_sub(offset.saturating_mul(60));
                    let Some(at) = Timestamp::from_second(at).ok() else {
                        continue;
                    };
                    (at, None)
                }
            };
            // Only a projection storing wall clocks keeps them widened: a
            // plain plan answers exactly the window it was asked for.
            let inside = if wall.is_some() && clocks {
                (wide_from..wide_to).contains(&at.as_second())
            } else {
                (window.start.as_second()..window.end.as_second()).contains(&at.as_second())
            };
            if !inside {
                continue;
            }
            found.push(ClockedReminder {
                reminder: Reminder {
                    at,
                    summary: one.occurrence.summary,
                    recurrence_id: one.recurrence_id,
                    acknowledged: None,
                },
                wall,
            });
        }
        found
    }

    fn reminders_inner(
        &self,
        window: Range<Timestamp>,
        display: &TimeZone,
        clocks: bool,
    ) -> Vec<ClockedReminder> {
        let cal = self.cst.decode();
        let through = through_year(&window);
        let zones = tzdb::zones(&cal.components, through);
        let timeline = IcalRecurTimeline::of_uid(&cal.components, &self.uid, &zones);
        let summaries = Summaries::of(&cal.components, &timeline, &zones);
        let floating = display
            .iana_name()
            .and_then(|name| tzdb::zone(name, through));

        // Two readings of the same firings: placed in the Display zone, and
        // as if on UTC, where the crate leaves a Floating or All-day time at
        // its written wall clock. The second gives the wall value of any
        // firing the first dates, even in a DST gap where converting back
        // from the instant would not round-trip. Only a caller storing wall
        // values pays for it.
        let slack = CLOCK_SLACK.as_secs();
        let wide_from = window.start.as_second().saturating_sub(2 * slack);
        let wide_to = window.end.as_second().saturating_add(2 * slack);
        let alarms = IcalAlarms::of_uid(&cal.components, &self.uid, &zones);
        let real = alarms.firings(wide_from, wide_to, floating.as_ref());
        let walled: Option<HashMap<FiringKey, i64>> = clocks.then(|| {
            alarms
                .firings(wide_from, wide_to, None)
                .into_iter()
                .map(|firing| (FiringKey::of(&firing), firing.instant))
                .collect()
        });

        let moz_ack = moz_lastack(&self.to_bytes());
        let all_day = self.names_dates();
        let set_zone = &timeline.set().zone;
        // Reminders follow the grid's visibility: an Override the Primary's
        // current rule no longer generates is hidden from the calendar (see
        // `placed`), so it fires no Reminder either rather than notify for an
        // Occurrence nobody can see. The identities are tested together in
        // one expansion of the stripped Series, so a tick pays for the
        // window, not for every firing.
        let identity = |firing: &IcalAlarmFiring| firing.occurrence.or(firing.over);
        let series = self.is_series();
        let wanted: Vec<_> = if series {
            real.iter().filter_map(identity).collect()
        } else {
            Vec::new()
        };
        let generated = self.generated_among(&wanted);
        real.into_iter()
            .filter(|firing| {
                !series
                    || identity(firing)
                        .is_none_or(|identity| generated.binary_search(&identity).is_ok())
            })
            .filter(|firing| {
                (window.start.as_second()..window.end.as_second()).contains(&firing.instant)
            })
            .filter_map(|firing| {
                let reminder = reminder_of(&firing, &summaries, moz_ack, all_day, set_zone)?;
                let wall = walled.as_ref().and_then(|walled| {
                    self.occurrence_is_wall(firing.over).then(|| {
                        walled
                            .get(&FiringKey::of(&firing))
                            .copied()
                            // The UTC reading is searched wider, so this is
                            // only a last resort: keep the Display civil
                            // reading rather than bake the zone into an
                            // instant that a zone change would never revise.
                            .unwrap_or_else(|| wall_of(display, reminder.at))
                    })
                });
                Some(ClockedReminder { reminder, wall })
            })
            .collect()
    }

    /// Whether a firing's Occurrence is told on a wall clock: its VEVENT's
    /// DTSTART is Floating or a date (no TZID, no trailing `Z`). `over` is the
    /// Override holding the alarm, on the Series' clock.
    fn occurrence_is_wall(&self, over: Option<IcalRecurDateTime>) -> bool {
        let identity = over.map(|at| {
            format!(
                "{:04}{:02}{:02}T{:02}{:02}{:02}",
                at.year, at.month, at.day, at.hour, at.minute, at.second
            )
        });
        let component = self.vevents().find(|event| {
            let written = prop_line(event, "RECURRENCE-ID").map(|line| line.raw_value_str());
            same_recurrence(written.as_deref(), identity.as_deref())
        });
        let Some(start) = component.and_then(|event| prop_line(event, "DTSTART")) else {
            return false;
        };
        !start.raw_value_str().ends_with('Z') && start.param::<TZID>().is_none()
    }
}

/// Whether a written RECURRENCE-ID names the identity an Occurrence was
/// expanded under. An All-day identity is a bare date, so a date-time
/// reading of the same day matches it.
fn same_recurrence(written: Option<&str>, identity: Option<&str>) -> bool {
    match (written, identity) {
        (None, None) => true,
        (Some(written), Some(identity)) => {
            let written = written.trim_end_matches('Z');
            let identity = identity.trim_end_matches('Z');
            written == identity || (written.len() == 8 && identity.starts_with(written))
        }
        _ => false,
    }
}

/// The wall clock `display` shows at an instant, in seconds as if on UTC.
fn wall_of(display: &TimeZone, at: Timestamp) -> i64 {
    display
        .to_datetime(at)
        .to_zoned_datetime(TimeZone::UTC)
        .map(|zoned| zoned.timestamp().as_second())
        .unwrap_or_else(|_| at.as_second())
}

/// A civil date's midnight as a wall-clock reading (seconds as if on UTC).
pub(crate) fn wall_date(date: Date) -> Option<i64> {
    date.to_zoned_datetime(TimeZone::UTC)
        .ok()
        .map(|zoned| zoned.timestamp().as_second())
}

/// A civil date-time as a wall-clock reading (seconds as if on UTC).
pub(crate) fn wall_seconds(at: DateTime) -> Option<i64> {
    at.to_zoned_datetime(TimeZone::UTC)
        .ok()
        .map(|zoned| zoned.timestamp().as_second())
}

/// The instant a wall-clock reading names in `display`, resolved as the
/// iCalendar expansion resolves a written time: a gap or a fold takes the
/// offset in force before it (RFC 5545 3.3.5).
pub(crate) fn resolve_wall(display: &TimeZone, wall: i64) -> Option<i64> {
    let civil = TimeZone::UTC.to_datetime(Timestamp::from_second(wall).ok()?);
    display
        .to_ambiguous_timestamp(civil)
        .compatible()
        .ok()
        .map(|at| at.as_second())
}

/// One firing of a Reminder with the wall clock it follows, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockedReminder {
    pub reminder: Reminder,
    /// The wall-clock seconds (as if on UTC) of a firing that follows a
    /// Floating or All-day Occurrence; `None` for a fixed instant.
    pub wall: Option<i64>,
}

/// What identifies the same firing between two readings of the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FiringKey {
    alarm: usize,
    repeat: u32,
    over: Option<i64>,
    occurrence: Option<i64>,
}

impl FiringKey {
    fn of(firing: &IcalAlarmFiring) -> Self {
        Self {
            alarm: firing.alarm,
            repeat: firing.repeat,
            over: firing.over.map(|at| at.seconds()),
            occurrence: firing.occurrence.map(|at| at.seconds()),
        }
    }
}

/// One alarm firing as a Reminder, filtered as the app has always filtered:
/// repetitions past the first, non-display actions and acknowledged alarms
/// produce none. Its Occurrence is named as `placed` names it, so a
/// Reminder opens the Occurrence it is for: by DATE when the Series names
/// its Occurrences so (see `names_dates`; a timed one at midnight is still
/// a date-time), with the `Z` of a UTC Series (`zone`).
fn reminder_of(
    firing: &IcalAlarmFiring,
    summaries: &Summaries,
    moz_ack: Option<i64>,
    all_day: bool,
    zone: &ical::recur::set::IcalRecurZone,
) -> Option<Reminder> {
    if firing.repeat != 0 {
        return None;
    }
    if firing.action.as_deref().is_some_and(|action| {
        !action.eq_ignore_ascii_case("DISPLAY") && !action.eq_ignore_ascii_case("AUDIO")
    }) {
        return None;
    }
    if firing.acknowledged.is_some_and(|ack| ack >= firing.instant) {
        return None;
    }
    if moz_ack.is_some_and(|ack| ack >= firing.instant) {
        return None;
    }
    let recurrence_id = firing
        .occurrence
        .map(|occurrence| recurrence_text(occurrence, all_day, zone));
    Some(Reminder {
        at: timestamp(firing.instant)?,
        summary: summaries.summary(firing.over),
        recurrence_id,
        acknowledged: firing.acknowledged.and_then(timestamp),
    })
}

fn utc_ical_datetime(at: i64) -> String {
    let at = IcalRecurDateTime::from_seconds(at);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        at.year, at.month, at.day, at.hour, at.minute, at.second
    )
}

/// A VTIMEZONE for `tzid` that resolves every wall time from `from` to `to`
/// (UTC seconds) on its own: the observance in force at `from` and each
/// transition up to `to`, as one-off observances without rules.
fn vtimezone(zone: &TimeZone, tzid: &str, from: i64, to: i64) -> String {
    let offset = |seconds: i32| {
        let sign = if seconds < 0 { '-' } else { '+' };
        let seconds = seconds.unsigned_abs();
        let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        if rest == 0 {
            format!("{sign}{hours:02}{minutes:02}")
        } else {
            format!("{sign}{hours:02}{minutes:02}{rest:02}")
        }
    };
    let observance = |kind: &str, onset: &str, before: i32, after: i32, name: &str| {
        let name = if name.is_empty() {
            String::new()
        } else {
            format!("TZNAME:{name}\r\n")
        };
        format!(
            "BEGIN:{kind}\r\nDTSTART:{onset}\r\nTZOFFSETFROM:{}\r\nTZOFFSETTO:{}\r\n{name}END:{kind}\r\n",
            offset(before),
            offset(after),
        )
    };
    let at = |second: i64| Timestamp::from_second(second).unwrap_or(Timestamp::UNIX_EPOCH);
    let from = at(from);
    let to = at(to);
    // The onset is written on the clock in force before it.
    let onset = |when: Timestamp, before: i32| {
        let local = when.as_second() + i64::from(before);
        at(local)
            .to_zoned_datetime(TimeZone::UTC)
            .strftime("%Y%m%dT%H%M%S")
            .to_string()
    };
    let kind = |dst: bool| if dst { "DAYLIGHT" } else { "STANDARD" };
    let start = from
        .checked_add(jiff::SignedDuration::from_secs(1))
        .unwrap_or(from);
    let mut observances = String::new();
    match zone.preceding(start).next() {
        Some(first) => {
            let before = zone.to_offset(first.timestamp() - jiff::SignedDuration::from_secs(1));
            observances.push_str(&observance(
                kind(first.dst().is_dst()),
                &onset(first.timestamp(), before.seconds()),
                before.seconds(),
                first.offset().seconds(),
                first.abbreviation(),
            ));
        }
        None => {
            let info = zone.to_offset_info(from);
            let fixed = info.offset().seconds();
            observances.push_str(&observance(
                kind(info.dst().is_dst()),
                "19700101T000000",
                fixed,
                fixed,
                info.abbreviation(),
            ));
        }
    }
    for next in zone.following(from).take_while(|t| t.timestamp() <= to) {
        let before = zone.to_offset(next.timestamp() - jiff::SignedDuration::from_secs(1));
        observances.push_str(&observance(
            kind(next.dst().is_dst()),
            &onset(next.timestamp(), before.seconds()),
            before.seconds(),
            next.offset().seconds(),
            next.abbreviation(),
        ));
    }
    format!("BEGIN:VTIMEZONE\r\nTZID:{tzid}\r\n{observances}END:VTIMEZONE\r\n")
}

impl EventResource {
    /// A new All-day Event: DATE values with an exclusive DTEND.
    pub fn compose_all_day(
        uid: &str,
        stamp: i64,
        changes: &Changes,
        start: &str,
        end: &str,
    ) -> Result<Vec<u8>, ParseError> {
        let date = |text: &str| {
            text.parse::<jiff::civil::Date>()
                .map(|value| format!("{:04}{:02}{:02}", value.year(), value.month(), value.day()))
                .map_err(|err| ParseError(err.to_string()))
        };
        let start = date(start)?;
        let end = date(end)?;
        let skeleton = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tca//EN\r\n\
             BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:{}\r\nDTSTART;VALUE=DATE:{}\r\n\
             DTEND;VALUE=DATE:{}\r\nSUMMARY:\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            utc_ical_datetime(stamp),
            start,
            end,
        );
        let mut event = Self::parse(skeleton)?;
        event
            .try_apply(&Edit::Update(Changes {
                times: None,
                ..changes.clone()
            }))
            .map_err(|err| ParseError(err.to_string()))?;
        Ok(event.to_bytes())
    }

    /// A new timed Event, written on the Display zone: `changes` gives its
    /// summary, location and times.
    pub fn compose(
        uid: &str,
        stamp: i64,
        changes: &Changes,
        display_zone: &str,
    ) -> Result<Vec<u8>, ParseError> {
        let (start, end) = changes.times.unwrap_or((stamp, stamp));
        let zone = TimeZone::get(display_zone).unwrap_or(TimeZone::UTC);
        let wall = |at: i64| {
            Timestamp::from_second(at)
                .ok()
                .map(|timestamp| {
                    timestamp
                        .to_zoned_datetime(zone.clone())
                        .strftime("%Y%m%dT%H%M%S")
                        .to_string()
                })
                .ok_or_else(|| ParseError("time is outside jiff's range".into()))
        };
        let timezone = vtimezone(&zone, display_zone, start.min(end), start.max(end));
        let start = wall(start)?;
        let end = wall(end)?;
        let skeleton = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tca//EN\r\n{timezone}\
             BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:{}\r\nDTSTART;TZID={}:{}\r\nDTEND;TZID={}:{}\r\n\
             SUMMARY:\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            utc_ical_datetime(stamp),
            display_zone,
            start,
            display_zone,
            end,
        );
        let mut event = Self::parse(skeleton)?;
        event
            .try_apply(&Edit::Update(changes.clone()))
            .map_err(|err| ParseError(err.to_string()))?;
        Ok(event.to_bytes())
    }

    /// Applies `edit`, changing only the lines it touches: every other byte
    /// stays as parsed. A change that cannot apply (an [`EditError`]) leaves
    /// the resource exactly as it was.
    pub fn try_apply(&mut self, edit: &Edit) -> Result<(), EditError> {
        let updates_meeting = match edit {
            Edit::SetSummary(_) => true,
            Edit::Update(changes) | Edit::Occurrence { changes, .. } => changes.updates_meeting(),
            Edit::SetPartstat { .. } => false,
        };
        if updates_meeting {
            let occurrence = match edit {
                Edit::Occurrence { recurrence_id, .. } => Some(recurrence_id.as_str()),
                _ => None,
            };
            self.updating_meeting(occurrence, |event| {
                event.apply_edit(edit)?;
                if let Edit::Update(changes) | Edit::Occurrence { changes, .. } = edit {
                    event.set_organizer(changes);
                }
                Ok(())
            })
        } else {
            self.apply_edit(edit)
        }
    }

    /// Runs an organizer's `edit`. On an Event that already was a meeting,
    /// each component it changed or added gets the next SEQUENCE, which is
    /// how attendees tell the update from what they have (RFC 5546 §2.1.4).
    /// An edit that changes nothing, such as a replay of one that already
    /// landed, bumps nothing.
    fn updating_meeting<E>(
        &mut self,
        occurrence: Option<&str>,
        edit: impl FnOnce(&mut Self) -> Result<(), E>,
    ) -> Result<(), E> {
        // An emptied attendee list leaves the ORGANIZER behind: inviting
        // somebody again is a later revision too.
        if !self
            .vevents()
            .any(|event| prop_line(event, "ORGANIZER").is_some())
        {
            return edit(self);
        }
        let was_meeting = self.organizer_with_attendees();
        let mut before: Vec<_> = self.vevents().map(shared_text).collect();
        // A new Override is measured against the Occurrence as the Series
        // gave it. Where none can be made, the edit itself says why.
        if let Some(recurrence_id) = occurrence {
            let mut unedited = self.clone();
            if unedited
                .apply_override(recurrence_id, &Changes::default())
                .is_ok()
            {
                before.extend(unedited.vevents().map(shared_text));
            }
        }
        edit(self)?;
        if !was_meeting && !self.organizer_with_attendees() {
            return Ok(());
        }
        for component in &mut self.cst.items {
            let IcalItem::Component(component) = component else {
                continue;
            };
            if is_vevent(component) && !before.contains(&shared_text(component)) {
                let next = prop_line(component, "SEQUENCE")
                    .and_then(|line| line.raw_value_str().trim().parse::<u32>().ok())
                    .unwrap_or(0)
                    .saturating_add(1)
                    .to_string();
                if prop_line(component, "SEQUENCE").is_none() {
                    component.push_line(IcalLine::text("SEQUENCE", next));
                } else {
                    set_prop(component, "SEQUENCE", &next);
                }
            }
        }
        Ok(())
    }

    /// Writes the ORGANIZER of `changes` on every component without one: a
    /// server refuses a resource whose components differ in it (RFC 6638
    /// §3.2.4.2).
    fn set_organizer(&mut self, changes: &Changes) {
        let Some(organizer) = &changes.organizer else {
            return;
        };
        for item in &mut self.cst.items {
            if let IcalItem::Component(component) = item
                && is_vevent(component)
                && prop_line(component, "ORGANIZER").is_none()
            {
                component.push_line(address_line("ORGANIZER", organizer));
            }
        }
    }

    fn apply_edit(&mut self, edit: &Edit) -> Result<(), EditError> {
        if let Edit::Update(changes) = edit {
            return self.update(changes);
        }
        if let Edit::Occurrence {
            recurrence_id,
            changes,
        } = edit
        {
            return self.apply_override(recurrence_id, changes);
        }
        // A scoped Reply edits only its Occurrence's component; every
        // other edit goes to the Primary, as before.
        let scoped =
            matches!(edit, Edit::SetPartstat { recurrence_id, .. } if !recurrence_id.is_empty());
        let event = if scoped {
            let Edit::SetPartstat {
                recurrence_id,
                attendee,
                ..
            } = edit
            else {
                unreachable!()
            };
            // The Override may be spelled differently than when the Reply was
            // queued (a server rewrite): resolve the identity first, as a
            // placed Occurrence does, instead of matching raw text.
            let resolve = |event: &Self| event.written_recurrence(recurrence_id);
            let mut target = resolve(self);
            if self.occurrence_mut(&target).is_none() {
                // "This one" on an Occurrence with no Override yet: the
                // Override is made from the Primary first (as an Occurrence
                // edit does), then the answer lands on its attendee line.
                // The attendee is checked before that write: a Reply that
                // can't apply must leave the resource unchanged.
                let present = self.primary().is_some_and(|primary| {
                    people_in(primary)
                        .attendees
                        .iter()
                        .any(|party| party.address.eq_ignore_ascii_case(attendee))
                });
                if !present {
                    return Err(EditError::AttendeeGone);
                }
                self.apply_override(recurrence_id, &Changes::default())?;
                target = resolve(self);
            }
            match self.occurrence_mut(&target) {
                Some(event) => event,
                None => return Err(EditError::AttendeeGone),
            }
        } else {
            self.primary_mut()
        };
        match edit {
            Edit::SetSummary(summary) => {
                set_summary(event, summary);
                Ok(())
            }
            Edit::Update(_) | Edit::Occurrence { .. } => unreachable!("applied above"),
            Edit::SetPartstat {
                attendee, partstat, ..
            } => {
                for item in &mut event.items {
                    let IcalItem::Prop(line) = item else { continue };
                    if !line.name.get().eq_ignore_ascii_case("ATTENDEE") {
                        continue;
                    }
                    if !line.raw_value_str().trim().eq_ignore_ascii_case(attendee) {
                        continue;
                    }
                    let escaper = line.value.escaper;
                    let partstat = PARTSTAT::encode(&Cow::from(partstat.as_str()), escaper);
                    if let Some(found) = line.param_mut::<PARTSTAT>() {
                        *found = partstat;
                    } else {
                        line.params.push(partstat);
                    }
                    return Ok(());
                }
                Err(EditError::AttendeeGone)
            }
        }
    }

    /// Bounds the Series so nothing happens at or after `at`, the cut
    /// Occurrence's identity text, civil on the Series' clock: the rule is
    /// ended at the last Occurrence before it, and the Overrides and
    /// exclusions at or after it travel to the new Series instead.
    ///
    /// Idempotent, so a replay may find the truncate already landed: a
    /// Series already generating nothing at or after the cut is left as is.
    pub fn truncate_at(&mut self, at: &str) -> Result<(), SplitError> {
        self.updating_meeting(None, |event| event.truncate_inner(at))
    }

    fn truncate_inner(&mut self, at: &str) -> Result<(), SplitError> {
        let clock = self.clock_for(at)?;
        if clock.unresolved {
            return Err(SplitError::UnresolvedZone);
        }
        let cut = cut_identity(at, &clock).ok_or(SplitError::BadCut)?;
        let Some(until) = self.truncate_bound(at)? else {
            return Ok(());
        };
        let exclude_dtstart = prop_line(self.primary().expect("checked above"), "RRULE").is_none()
            && civil_of(self.primary().expect("checked above"), "DTSTART")
                .is_some_and(|start| start >= cut);
        let primary = self.primary_mut();
        bound_rule(primary, &until);
        filter_datelist(primary, "EXDATE", &clock, |id| id < cut);
        filter_datelist(primary, "RDATE", &clock, |id| id < cut);
        if exclude_dtstart {
            // An RDATE-only Primary has no rule to end before DTSTART,
            // and DTSTART always occurs: exclude it explicitly so the
            // head does not keep the cut Occurrence.
            if let Some(line) = prop_line(primary, "DTSTART") {
                let mut exdate = line.clone();
                exdate.name.set("EXDATE");
                primary.push_line(exdate);
            }
        }
        drop_overrides(&mut self.cst, &clock, |id| id < cut);
        Ok(())
    }

    /// Whether nothing in this resource happens at or after `at`:
    /// the standing shape of a completed truncation, including a
    /// one-off head a Split left behind.
    /// The end instant of the RDATE period starting at `want`, if the
    /// Primary RDATEs one there (a period with an explicit end, the end
    /// given as a duration, or a lone date whose span is the Primary's).
    fn rdate_period_end(&self, want: IcalRecurDateTime, clock: &Clock) -> Option<i64> {
        self.rdate_period(want, clock, true)
    }

    /// [`Self::rdate_period_end`], with `plain` deciding whether a lone RDATE
    /// date (no period written) falls back to the Primary's span.
    fn rdate_period(&self, want: IcalRecurDateTime, clock: &Clock, plain: bool) -> Option<i64> {
        let primary = self.primary()?;
        for item in &primary.items {
            let IcalItem::Prop(line) = item else { continue };
            if !line.name.get().eq_ignore_ascii_case("RDATE") {
                continue;
            }
            let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
            for value in line.raw_value_str().split(',') {
                let value = value.trim();
                let (start, rest) = match value.split_once('/') {
                    Some((start, rest)) => (start, Some(rest)),
                    None => (value, None),
                };
                if identity_of(start.trim(), tzid.as_deref(), clock) != Some(want) {
                    continue;
                }
                let start_instant = series_instant(want, clock);
                return match rest {
                    Some(end) if end.starts_with(['P', 'p']) => {
                        let span = end.parse::<jiff::Span>().ok()?;
                        Some(start_instant + span_total_seconds(&span))
                    }
                    Some(end) => {
                        // Resolve the end on its written clock: a UTC
                        // end names its instant directly (series-clock
                        // conversion loses the repeated-hour pass).
                        let end = end.trim();
                        if end.ends_with(['Z', 'z']) {
                            Some(
                                IcalRecurDateTime::parse(end.trim_end_matches(['Z', 'z']))
                                    .ok()?
                                    .seconds(),
                            )
                        } else {
                            // The matching line, not the first RDATE one: its
                            // TZID is the clock this end was written on.
                            let written_civil =
                                IcalRecurDateTime::parse(end.trim_end_matches(['Z', 'z'])).ok()?;
                            instant_of_civil(written_civil, line, clock)
                        }
                    }
                    None => {
                        if !plain {
                            return None;
                        }
                        let (_, primary_end) = self.times()?;
                        Some(start_instant + (primary_end - self.times()?.0))
                    }
                };
            }
        }
        None
    }

    /// Whether the Primary's rules (the rule and RDATEs, EXDATEs aside)
    /// generate `identity`, the Overrides left out: an Override's identity is
    /// a literal instance to the crate whether or not a rule makes it, but
    /// it shows only when one does. Unreadable copies keep it.
    fn generated_by_rules(&self, identity: IcalRecurDateTime) -> bool {
        self.generated_among(&[identity])
            .binary_search(&identity)
            .is_ok()
    }

    /// The identities among `wanted` the Primary's rules generate, the
    /// Overrides left out: [`generated_by_rules`](Self::generated_by_rules)
    /// for many identities at once. The resource is stripped and the set
    /// walked once, from the first identity to the last, instead of once per
    /// identity. Answers sorted by identity. Unreadable copies keep every
    /// identity.
    fn generated_among(&self, wanted: &[IcalRecurDateTime]) -> Vec<IcalRecurDateTime> {
        let mut wanted = wanted.to_vec();
        wanted.sort_unstable();
        let Some(through) = wanted.last().copied() else {
            return Vec::new();
        };
        let Ok(clock) = self.clock_through(Some(through.year)) else {
            return wanted;
        };
        let mut stripped = self.clone();
        drop_overrides(&mut stripped.cst, &clock, |_| false);
        // Generation ignores exclusion: an EXDATE'd identity is generated,
        // just excluded, and the Override beside it is what shows.
        remove_prop(stripped.primary_mut(), "EXDATE");
        let cal = stripped.cst.decode();
        let zones = tzdb::zones(&cal.components, through.year + 1);
        let set = IcalRecurSet::of_uid_in(&cal.components, &stripped.uid, &zones);
        let series_zone = match &set.zone {
            ical::recur::set::IcalRecurZone::Tz(id) => zones.iter().find(|zone| &zone.id == id),
            _ => None,
        };
        let mut visible = match series_zone {
            Some(zone) => set.expand_in_zone(zone),
            None => set.expand(),
        };
        visible.skip_to(wanted[0]);
        let mut generated = Vec::new();
        for occurrence in visible {
            if occurrence.id > through {
                break;
            }
            if wanted.binary_search(&occurrence.id).is_ok() {
                generated.push(occurrence.id);
            }
        }
        generated
    }

    /// Whether `recurrence_id` names the Series' first Occurrence: a
    /// Split there would be identical to editing all of it (decision #8).
    pub fn is_first_occurrence(&self, recurrence_id: Option<&str>) -> bool {
        let Some(recurrence_id) = recurrence_id else {
            return false;
        };
        let Ok(clock) = self.clock_for(recurrence_id) else {
            return false;
        };
        let Some(want) = identity_of(recurrence_id, None, &clock) else {
            return false;
        };
        // Both identities read on the Series' clock: comparing one as
        // an instant against DTSTART's civil seconds mixes clocks for
        // zoned Series.
        self.primary()
            .and_then(|primary| civil_of(primary, "DTSTART"))
            == Some(want)
    }

    pub fn ends_before(&self, at: &str) -> Result<bool, SplitError> {
        let clock = self.clock_for(at)?;
        if clock.unresolved {
            return Err(SplitError::UnresolvedZone);
        }
        let cut = cut_identity(at, &clock).ok_or(SplitError::BadCut)?;
        Ok(!self.walk_to(cut)?.at_or_after)
    }

    /// The UNTIL value [`truncate_at`](Self::truncate_at) would write for
    /// a cut at `at`, without writing it: `None` when nothing happens at
    /// or after the cut (the truncate is already the standing shape).
    /// The push persists this before its PUT, so a retry can recognise
    /// its own truncate by the bound it wrote.
    pub fn truncate_bound(&self, at: &str) -> Result<Option<String>, SplitError> {
        let clock = self.clock_for(at)?;
        if clock.unresolved {
            return Err(SplitError::UnresolvedZone);
        }
        let cut = cut_identity(at, &clock).ok_or(SplitError::BadCut)?;
        let primary = self.primary().ok_or(SplitError::NotSeries)?;
        // An already-ended head is recognised before the Series check:
        // truncating an RDATE-only head at its start removes every
        // RDATE (and rule) it had, so identity must come from the
        // occurrence walk — nothing left at or after the cut is the
        // no-op shape, while a true one-off still occurring there is
        // not a Series to bound.
        let walk = self.walk_to(cut)?;
        if !walk.at_or_after {
            return Ok(None);
        }
        if !is_series(primary) {
            return Err(SplitError::NotSeries);
        }
        // The cut is the first Occurrence: the old Series is left with
        // nothing at all, which the wire says by ending its rule before it
        // starts — the convention a client writes when every Occurrence
        // is gone.
        let start = IcalRecurDateTime::from_seconds(self.series_start() - DAY_SECONDS);
        // The bound comes from the rule alone: an RDATE after the last
        // rule Occurrence must not extend a COUNT-bounded rule when
        // COUNT is dropped for UNTIL (daily-from-Jan-5 COUNT=1 with an
        // RDATE on Jan 8 would otherwise gain Jan 6 and 7).
        let bound = walk.last_rule.unwrap_or(start);
        Ok(Some(until_text(bound, &clock).ok_or(SplitError::BadCut)?))
    }

    /// Composes the new Series a Split at `at` creates under `uid`: the cut
    /// Occurrence and every one after it, same rule and same zone, with the
    /// Overrides and exclusions at or after the cut carried over verbatim.
    /// The returned bytes are the new resource, ready to be created under
    /// a fresh href.
    pub fn split_tail(&self, at: &str, uid: &str) -> Result<Vec<u8>, SplitError> {
        let clock = self.clock_for(at)?;
        if clock.unresolved {
            return Err(SplitError::UnresolvedZone);
        }
        let cut = cut_identity(at, &clock).ok_or(SplitError::BadCut)?;
        let primary = self.primary().ok_or(SplitError::NotSeries)?;
        if !is_series(primary) {
            return Err(SplitError::NotSeries);
        }
        let walk = self.walk_to(cut)?;
        if !walk.cut_is {
            return Err(SplitError::CutGone);
        }
        let mut tail = self.cst.clone();
        let tail_primary = primary_mut(&mut tail).expect("the clone keeps its Primary");
        // The new Series starts at the first rule Occurrence at or
        // after the cut, preserving the rule's phase when the cut came
        // from an RDATE between rule Occurrences (the cut RDATE itself
        // travels below). With no rule Occurrence left, the tail is
        // RDATEs only and the rule goes.
        let (dtstart_id, drop_rule) = match walk.next_rule {
            Some(next) => (next, false),
            None => (cut, true),
        };
        set_prop(tail_primary, "UID", uid);
        set_prop(tail_primary, "DTSTART", &identity_text(dtstart_id, &clock));
        if prop_line(primary, "DTEND").is_some() {
            // Elapsed, not civil, and each endpoint on its own clock:
            // a Primary crossing a DST jump has a civil span an hour
            // longer than its true duration, and a DTEND written in
            // UTC or another zone must be resolved as written, not as
            // DTSTART's wall time. The zone horizon covers the tail's
            // own start year, which can sit far past the cut's. An end
            // that cannot be resolved or rewritten rejects the Split
            // outright — queueing a tail with a stale DTEND would
            // silently corrupt every later Occurrence's end.
            let clock = self.clock_through(Some(dtstart_id.year))?;
            let start_line = prop_line(primary, "DTSTART").expect("clock came from it");
            let end_line = prop_line(primary, "DTEND").expect("checked above");
            let start_i = instant_of(start_line, &clock).ok_or(SplitError::UnresolvedZone)?;
            let end_i = instant_of(end_line, &clock).ok_or(SplitError::UnresolvedZone)?;
            // dtstart_id is told on DTSTART's clock.
            let placed = instant_of_civil(dtstart_id, start_line, &clock)
                .ok_or(SplitError::UnresolvedZone)?;
            let moved_instant = placed.saturating_add(end_i.saturating_sub(start_i));
            let (end_text, drop_tzid) = format_instant(moved_instant, end_line, &clock)
                .ok_or(SplitError::UnresolvedZone)?;
            set_prop(tail_primary, "DTEND", &end_text);
            if drop_tzid {
                // The moved end fell in a repeated fall-back hour: its
                // local spelling would read back an hour early under
                // TZID, so it was written in UTC and the parameter goes.
                drop_param(tail_primary, "DTEND", "TZID");
            }
        }
        if drop_rule {
            remove_prop(tail_primary, "RRULE");
        }
        // The rule keeps its end; a COUNT that counted the Occurrences
        // before the cut is recounted for the ones that travel.
        recount_rule(tail_primary, walk.before);
        filter_datelist(tail_primary, "EXDATE", &clock, |id| id >= cut);
        filter_datelist(tail_primary, "RDATE", &clock, |id| id >= cut);
        drop_overrides(&mut tail, &clock, |id| id >= cut);
        // One UID per resource: the Overrides that traveled take the new
        // Series' name too.
        set_uids(&mut tail, uid);
        for item in &mut tail.items {
            if let IcalItem::Component(component) = item
                && is_vevent(component)
            {
                forget_answers(component);
            }
        }
        Ok(tail.to_bytes())
    }

    /// Applies a "this and following" edit to a Split's `tail`, composed
    /// by `split_tail(at, ..)` from this Series. The edit's times are
    /// told for the cut Occurrence; on a regular cut the tail starts
    /// there, so they land as written — but when the cut is an extra
    /// RDATE between rule Occurrences, the tail's rule starts at the
    /// next rule Occurrence, and only the delta (start and duration)
    /// may move it, together with its explicit dates.
    /// Moves the tail's own start back to the cut when the cut sits before
    /// it, keeping the duration: used before a repeat change, whose new rule
    /// begins at DTSTART and would otherwise drop a cut carried by an RDATE.
    fn reanchor_tail_at_cut(&self, tail: &mut EventResource, at: &str) -> Result<(), EditError> {
        let clock = self.clock_for(at).map_err(|_| EditError::NotTimed)?;
        let cut = cut_identity(at, &clock).ok_or(EditError::NotTimed)?;
        let cut_start = series_instant(cut, &clock);
        let (tail_start, tail_end) = tail.times().ok_or(EditError::NotTimed)?;
        // An explicit RDATE period end is the selected Occurrence's own span
        // even when the tail already starts at the cut (the period was the
        // last Occurrence): the repeat change removes the RDATE below, so
        // this is the last chance to keep its duration.
        let period_end = self.rdate_period(cut, &clock, false);
        if cut_start >= tail_start && period_end.is_none() {
            return Ok(());
        }
        let duration = period_end
            .map(|end| end - cut_start)
            .unwrap_or(tail_end - tail_start);
        let (start, end) = {
            let primary = tail.primary().ok_or(EditError::NotTimed)?;
            times_text_on(&clock, primary, cut_start, cut_start + duration)?
        };
        let primary = tail.primary_mut();
        set_prop(primary, "DTSTART", &start.0);
        if start.1 {
            drop_param(primary, "DTSTART", "TZID");
        }
        match end {
            End::At(text, drop) => {
                set_prop(primary, "DTEND", &text);
                if drop {
                    drop_param(primary, "DTEND", "TZID");
                }
            }
            End::Lasting(text) => {
                remove_prop(primary, "DURATION");
                primary.push_line(IcalLine::text("DURATION", text));
            }
        }
        Ok(())
    }

    pub fn retime_tail(
        &self,
        tail: &mut EventResource,
        at: &str,
        changes: &Changes,
    ) -> Result<(), EditError> {
        // A repeat replacement starts at the tail's DTSTART. When the cut is
        // an extra RDATE before the next rule Occurrence, the tail carried it
        // only as an RDATE, which the replacement drops: start the new Series
        // at the cut instead.
        if changes.recurrence.is_some() {
            self.reanchor_tail_at_cut(tail, at)?;
        }
        let Some((new_start, new_end)) = changes.times else {
            return tail.try_apply(&Edit::Update(changes.clone()));
        };
        let clock = self.clock_for(at).map_err(|_| EditError::NotTimed)?;
        let cut = cut_identity(at, &clock).ok_or(EditError::NotTimed)?;
        let cut_instant = series_instant(cut, &clock);
        // The shift is measured from where the selected occurrence
        // actually sits: a moved Override's placed start, not its
        // recurrence identity (which the tail's rule alone would use).
        let placed_start = self
            .vevents()
            .filter_map(|event| {
                let line = prop_line(event, "RECURRENCE-ID")?;
                let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
                (identity_of(line.raw_value_str().as_ref(), tzid.as_deref(), &clock) == Some(cut))
                    .then(|| prop_line(event, "DTSTART"))
                    .flatten()
                    .and_then(|line| instant_of(line, &clock))
            })
            .next()
            .unwrap_or(cut_instant);
        let (tail_start, _) = tail.times().ok_or(EditError::NotTimed)?;
        let shifted_start = tail_start + (new_start - placed_start);
        tail.try_apply(&Edit::Update(Changes {
            times: Some((shifted_start, shifted_start + (new_end - new_start))),
            ..changes.clone()
        }))?;
        // The selected Override in the tail keeps its own time through
        // the shift above (it does not mirror its identity): put it
        // where the drag asked.
        if placed_start != cut_instant {
            for component in tail.overrides_mut() {
                let at_placed = prop_line(component, "DTSTART")
                    .and_then(|line| instant_of(line, &clock))
                    .is_some_and(|start| start == placed_start);
                if at_placed {
                    set_line_instant(component, "DTSTART", new_start, &clock)?;
                    if prop_line(component, "DTEND").is_some() {
                        set_line_instant(component, "DTEND", new_end, &clock)?;
                    } else if prop_line(component, "DURATION").is_some() {
                        let duration = (new_end - new_start).max(0);
                        let all_day = prop_line(component, "DTSTART")
                            .is_some_and(|start| !start.raw_value_str().contains(['T', 't']));
                        set_prop(
                            component,
                            "DURATION",
                            &if all_day {
                                format!("P{}D", duration / 86_400)
                            } else {
                                format!("PT{duration}S")
                            },
                        );
                    } else if prop_line(component, "DTSTART")
                        .is_some_and(|start| !start.raw_value_str().contains(['T', 't']))
                        && new_end - new_start != 86_400
                    {
                        component.push_line(IcalLine::text(
                            "DURATION",
                            format!("P{}D", (new_end - new_start) / 86_400),
                        ));
                    }
                    break;
                }
            }
        }
        Ok(())
    }

    /// The Primary's SUMMARY text, if it has one.
    pub fn summary(&self) -> Option<String> {
        self.edited()
            .and_then(|primary| primary.prop::<SUMMARY>())
            .map(|summary| summary.0.into_owned())
    }

    /// The PARTSTAT parameter on the named attendee's line, if the
    /// attendee is present and carries one.
    pub fn partstat(&self, attendee: &str) -> Option<String> {
        self.partstat_for(attendee, "")
    }

    /// The PARTSTAT on an attendee's line within one Occurrence's
    /// component (`recurrence_id` empty = the Primary's).
    pub fn partstat_for(&self, attendee: &str, recurrence_id: &str) -> Option<String> {
        let primary = if recurrence_id.is_empty() {
            self.primary()?
        } else {
            self.vevents().find(|event| {
                prop_line(event, "RECURRENCE-ID").is_some_and(|line| {
                    line.raw_value_str()
                        .trim()
                        .eq_ignore_ascii_case(recurrence_id.trim())
                })
            })?
        };
        for item in &primary.items {
            let IcalItem::Prop(line) = item else { continue };
            if !line.name.get().eq_ignore_ascii_case("ATTENDEE") {
                continue;
            }
            if line.raw_value_str().trim().eq_ignore_ascii_case(attendee) {
                return line
                    .param::<PARTSTAT>()
                    .map(|partstat| partstat.into_owned());
            }
        }
        None
    }

    /// `recurrence_id`'s identity as this resource writes it: resolved
    /// through the Series' clock first, so a server's respelling still
    /// matches, and empty for a whole-Event answer.
    pub fn written_recurrence(&self, recurrence_id: &str) -> String {
        if recurrence_id.is_empty() {
            return String::new();
        }
        self.recurrence_identity(recurrence_id)
            .and_then(|identity| self.written_recurrence_id(&identity))
            .unwrap_or_else(|| recurrence_id.to_owned())
    }

    /// Whether the attendee's line in the component `recurrence_id` names
    /// already carries `partstat`: a plain PUT would write the same
    /// PARTSTAT again, which RFC 6638 need not turn into a new REPLY.
    pub fn carries_answer(&self, attendee: &str, partstat: &str, recurrence_id: &str) -> bool {
        let written = self.written_recurrence(recurrence_id);
        // A scoped answer must be on an actual Override: `partstat_for`
        // would otherwise find the Primary's matching answer.
        if !written.is_empty() && !self.has_override(&written) {
            return false;
        }
        self.partstat_for(attendee, &written)
            .is_some_and(|found| found.eq_ignore_ascii_case(partstat))
    }

    /// Adds `SCHEDULE-FORCE-SEND=REPLY` to the ORGANIZER line of the
    /// component `recurrence_id` names, as [`people`](Self::people) reads
    /// it: the attendee asks the server to send the REPLY again even though
    /// no PARTSTAT changed (RFC 6638 §3.2.7, §7.2). Answers whether an
    /// ORGANIZER line was there to carry the parameter.
    pub fn force_send_reply(&mut self, recurrence_id: &str) -> bool {
        let written = self.written_recurrence(recurrence_id);
        let component = if written.is_empty() {
            Some(self.primary_mut())
        } else if self.has_override(&written) {
            self.occurrence_mut(&written)
        } else {
            None
        };
        let Some(component) = component else {
            return false;
        };
        component
            .items
            .iter_mut()
            .find_map(|item| match item {
                IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case("ORGANIZER") => {
                    Some(line)
                }
                _ => None,
            })
            .is_some_and(|line| {
                let escaper = line.value.escaper;
                let force = SCHEDULE_FORCE_SEND::encode(&Cow::from("REPLY"), escaper);
                match line.param_mut::<SCHEDULE_FORCE_SEND>() {
                    Some(found) => *found = force,
                    None => line.params.push(force),
                }
                true
            })
    }

    /// Removes every `SCHEDULE-FORCE-SEND` parameter, answering whether
    /// any was there: the server must not keep it in the stored resource
    /// (RFC 6638 §7.2), so a read-back that echoes it is cleaned before it
    /// becomes the canonical copy.
    pub fn strip_schedule_force_send(&mut self) -> bool {
        let mut stripped = false;
        for item in &mut self.cst.items {
            if let IcalItem::Component(component) = item {
                stripped |= strip_params(component, &["SCHEDULE-FORCE-SEND"]);
            }
        }
        stripped
    }

    /// The bytes without what the server and tca tell each other about
    /// delivery, to compare what an edit wrote with what came back.
    pub(crate) fn bytes_without_delivery(&self) -> Vec<u8> {
        let mut copy = self.clone();
        for item in &mut copy.cst.items {
            if let IcalItem::Component(component) = item {
                strip_params(component, &["SCHEDULE-FORCE-SEND", "SCHEDULE-STATUS"]);
            }
        }
        copy.to_bytes()
    }

    /// Applies an [`Edit::Update`] to the Primary. New times are written
    /// on each line's own clock (its TZID, UTC or floating form), so the
    /// Event keeps the zone it was written in; an end given as DURATION,
    /// or not at all, becomes a DURATION.
    fn update(&mut self, changes: &Changes) -> Result<(), EditError> {
        if let Some(kind) = &changes.kind {
            let (start, end) = changes.times.ok_or(EditError::NotTimed)?;
            if self.is_series() {
                return Err(EditError::SeriesKindChange);
            }
            let mut probe = self.clone();
            probe.retype(kind, start, end)?;
            probe.update_inner(changes)?;
            *self = probe;
            return Ok(());
        }
        // A Series ("all") edit also reaches its Overrides and EXDATEs
        // (see update_inner): work on a clone, so a shift that cannot
        // be told on the Series' clock leaves every byte alone. A repeat
        // rule can fail on its own (its end before the start), after the
        // times were written: probe that too.
        if self.is_series() || changes.recurrence.is_some() {
            let mut probe = self.clone();
            probe.update_inner(changes)?;
            *self = probe;
            return Ok(());
        }
        self.update_inner(changes)
    }

    /// Rewrites the Primary's DTSTART and DTEND (dropping a DURATION) as
    /// `kind` at `start` and `end`, in place, so the ordinary update can
    /// then write the exact times on their new clock. A timed kind also
    /// gets a VTIMEZONE for its zone unless the resource defines one.
    fn retype(&mut self, kind: &Kind, start: i64, end: i64) -> Result<(), EditError> {
        let (start_line, end_line) = match kind {
            Kind::AllDay => {
                let date = |at: i64| {
                    let at = IcalRecurDateTime::from_seconds(at);
                    format!("{:04}{:02}{:02}", at.year, at.month, at.day)
                };
                (
                    format!("DTSTART;VALUE=DATE:{}", date(start)),
                    format!("DTEND;VALUE=DATE:{}", date(end)),
                )
            }
            Kind::Timed(zone_name) => {
                let zone = TimeZone::get(zone_name).map_err(|_| EditError::NotTimed)?;
                let wall = |at: i64| {
                    Timestamp::from_second(at).ok().map(|at| {
                        at.to_zoned_datetime(zone.clone())
                            .strftime("%Y%m%dT%H%M%S")
                            .to_string()
                    })
                };
                self.define_zone(zone_name, &zone, start.min(end), start.max(end))?;
                (
                    format!(
                        "DTSTART;TZID={zone_name}:{}",
                        wall(start).ok_or(EditError::NotTimed)?
                    ),
                    format!(
                        "DTEND;TZID={zone_name}:{}",
                        wall(end).ok_or(EditError::NotTimed)?
                    ),
                )
            }
        };
        let raw = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n{start_line}\r\n{end_line}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let mut lines = IcalCst::parse(raw.as_bytes())
            .ok()
            .and_then(|calendar| {
                calendar.items.into_iter().find_map(|item| match item {
                    IcalItem::Component(event) => Some(event.into_static().items),
                    _ => None,
                })
            })
            .ok_or(EditError::NotTimed)?
            .into_iter()
            .filter(|item| matches!(item, IcalItem::Prop(_)));
        let (Some(new_start), Some(new_end)) = (lines.next(), lines.next()) else {
            return Err(EditError::NotTimed);
        };
        let primary = self.primary_mut();
        let named = |item: &IcalItem<'_>, name: &str| matches!(item, IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case(name));
        let at = primary
            .items
            .iter()
            .position(|item| named(item, "DTSTART"))
            .ok_or(EditError::NotTimed)?;
        primary.items[at] = new_start;
        primary
            .items
            .retain(|item| !named(item, "DTEND") && !named(item, "DURATION"));
        primary.items.insert(at + 1, new_end);
        Ok(())
    }

    /// Adds a VTIMEZONE for `zone_name` unless the resource defines one.
    fn define_zone(
        &mut self,
        zone_name: &str,
        zone: &TimeZone,
        from: i64,
        to: i64,
    ) -> Result<(), EditError> {
        let defined = self.cst.items.iter().any(|item| {
            matches!(item, IcalItem::Component(child)
                if child.begin.as_ref().is_some_and(|begin| {
                    begin.raw_value_str().eq_ignore_ascii_case("VTIMEZONE")
                }) && prop_line(child, "TZID")
                    .is_some_and(|tzid| tzid.raw_value_str().trim() == zone_name))
        });
        if !defined {
            let text = vtimezone(zone, zone_name, from, to);
            let timezone =
                IcalCst::parse(format!("BEGIN:VCALENDAR\r\n{text}END:VCALENDAR\r\n").as_bytes())
                    .ok()
                    .and_then(|calendar| {
                        calendar.items.into_iter().find_map(|item| match item {
                            IcalItem::Component(child) => Some(child.into_static()),
                            _ => None,
                        })
                    })
                    .ok_or(EditError::NotTimed)?;
            let at = self
                .cst
                .items
                .iter()
                .position(|item| matches!(item, IcalItem::Component(_)))
                .unwrap_or(self.cst.items.len());
            self.cst
                .items
                .insert(at, IcalItem::Component(Box::new(timezone)));
        }
        Ok(())
    }

    /// Adds a VTIMEZONE for each zone the times name and the resource no
    /// longer defines: restored lines may bring one back.
    fn define_zones(&mut self) {
        const DAY: i64 = 86_400;
        let own = self.times();
        let mut zones: BTreeMap<String, (i64, i64)> = BTreeMap::new();
        for component in self.vevents() {
            for name in ["RECURRENCE-ID", "DTSTART", "DTEND"] {
                let Some(line) = prop_line(component, name) else {
                    continue;
                };
                let (Some(tzid), Some(at)) = (line.param::<TZID>(), civil_of(component, name))
                else {
                    continue;
                };
                // Read as on UTC, which is off by less than a day.
                let (mut from, mut to) = (at.seconds() - DAY, at.seconds() + DAY);
                if let (Some((start, end)), false) = (own, has_recurrence_id(component)) {
                    (from, to) = (start.min(end), start.max(end));
                }
                zones
                    .entry(tzid.into_owned())
                    .and_modify(|range| *range = (range.0.min(from), range.1.max(to)))
                    .or_insert((from, to));
            }
        }
        for (name, (from, to)) in zones {
            // A zone the database does not know was never tca's to define.
            if let Ok(zone) = TimeZone::get(&name) {
                let _ = self.define_zone(&name, &zone, from, to);
            }
        }
    }

    fn update_inner(&mut self, changes: &Changes) -> Result<(), EditError> {
        if changes.times.is_some() && self.is_all_day() != changes.all_day {
            return Err(EditError::NotTimed);
        }
        let was_series = self.is_series();
        let was = BeforeEdit::of(self);
        let times = match changes.times {
            Some((start, end)) => Some(self.times_text(start, end)?),
            None => None,
        };
        if was_series && matches!(&times, Some(((_, true), _))) {
            return Err(EditError::UnrepresentableSeriesStart);
        }
        let primary = self.primary_mut();
        if let Some(summary) = &changes.summary {
            set_summary(primary, summary);
        }
        if let Some(location) = &changes.location {
            set_location(primary, location);
        }
        match changes.description.as_deref() {
            Some("") => remove_prop(primary, "DESCRIPTION"),
            Some(description) => set_description(primary, description),
            None => {}
        }
        if let Some(categories) = &changes.categories {
            set_categories(primary, categories);
        }
        if let Some(class) = changes.class {
            set_class(primary, class);
        }
        if let Some(transparency) = changes.transparency {
            set_transparency(primary, transparency);
        }
        if let Some(reminders) = changes.reminders.as_deref() {
            set_reminders(primary, reminders);
        }
        if let Some(times) = times {
            set_times(primary, times);
        }
        if was_series {
            self.reach_overrides(changes, &was)?;
        }
        // After a time shift reached the rule: the new rule is written whole,
        // already told on the new DTSTART, so it must not be shifted again.
        if let Some(recurrence) = &changes.recurrence {
            self.apply_recurrence(recurrence)?;
        }
        // The whole Event's list: an Override names its own attendees, and
        // someone removed from the Series must not stay invited to one.
        for item in &mut self.cst.items {
            if let IcalItem::Component(component) = item
                && is_vevent(component)
            {
                edit_attendees(component, changes);
            }
        }
        Ok(())
    }

    /// Writes a repeat change on the Primary: a set replaces every rule,
    /// extra date and exclusion with the one written rule (Overrides are
    /// separate components and stay), a remove drops them all.
    fn apply_recurrence(&mut self, change: &RecurrenceChange) -> Result<(), EditError> {
        // A far UNTIL is resolved on the Series' clock: load the zone's
        // transitions through that year, not just past DTSTART's.
        let until_year = match change {
            RecurrenceChange::Set {
                rule:
                    Recurrence {
                        end: RecurrenceEnd::Until { date },
                        ..
                    },
            } => date.get(..4).and_then(|year| year.parse::<i32>().ok()),
            _ => None,
        };
        let clock = self
            .clock_through(until_year)
            .map_err(|_| EditError::NotTimed)?;
        // Without the zone a zoned Series' UNTIL would be written on the wrong
        // clock (or without its UTC form): refuse it, but Never and Count
        // need no zone.
        if clock.unresolved && until_year.is_some() {
            return Err(EditError::NotTimed);
        }
        let start = self
            .primary()
            .and_then(|primary| civil_of(primary, "DTSTART"))
            .ok_or(EditError::NotTimed)?;
        let parts = match change {
            RecurrenceChange::Remove => None,
            RecurrenceChange::Set { rule } => {
                if rule.problem().is_some() {
                    return Err(EditError::BadRecurrence);
                }
                Some(written_rule(rule, start, &clock)?)
            }
        };
        let primary = self.primary_mut();
        primary.items.retain(
            |item| !matches!(item, IcalItem::Prop(line) if is_recurrence_prop(line.name.get())),
        );
        let Some(parts) = parts else {
            return Ok(());
        };
        let at = primary
            .items
            .iter()
            .position(|item| matches!(item, IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case("DTSTART")))
            .ok_or(EditError::NotTimed)?;
        let mut line = match &primary.items[at] {
            IcalItem::Prop(line) => line.clone(),
            _ => return Err(EditError::NotTimed),
        };
        line.name.set("RRULE");
        line.params.clear();
        set_rule_value(&mut line, &parts);
        primary.items.insert(at + 1, IcalItem::Prop(line));
        Ok(())
    }

    /// Decision #8, scope "all": a field change reaches an Override only
    /// where that field still equals the Series' old Primary value (the
    /// Override never changed it individually), and a time change shifts
    /// EXDATEs and RECURRENCE-IDs by the Primary's shift. An Override
    /// whose own start differs from its RECURRENCE-ID keeps its times;
    /// one that merely mirrors the Occurrence's times moves with them.
    fn reach_overrides(&mut self, changes: &Changes, was: &BeforeEdit) -> Result<(), EditError> {
        let shift = match (changes.times, was.times) {
            (Some(new), Some(old)) => Some(self.series_shift(old, new)?),
            (Some(_), None) => return Err(EditError::NotTimed),
            _ => None,
        };
        for component in self.overrides_mut() {
            follow_fields(component, changes, was);
            if let Some(shift) = &shift {
                Self::shift_override(component, shift)?;
            }
        }
        // A repeat change replaces every rule, RDATE and EXDATE below:
        // shifting or rejecting the old rule first would only get in its way.
        match shift {
            Some(shift) if changes.recurrence.is_none() => {
                shift_recurrence(self.primary_mut(), &shift)
            }
            _ => Ok(()),
        }
    }

    /// How far a Series moves when its `old` start and end become `new`.
    fn series_shift(&self, old: (i64, i64), new: (i64, i64)) -> Result<SeriesShift, EditError> {
        let year = IcalRecurDateTime::from_seconds(new.0.max(new.1)).year;
        let clock = self
            .clock_through(Some(year))
            .map_err(|_| EditError::NotTimed)?;
        if clock.unresolved {
            return Err(EditError::NotTimed);
        }
        let civil = |instant: i64| match &clock.zone {
            Some(zone) => zone.local(instant).seconds(),
            None => instant,
        };
        let (was_start, new_start) = (civil(old.0), civil(new.0));
        let was_civil_duration = civil(old.1) - was_start;
        Ok(SeriesShift {
            was_duration: old.1 - old.0,
            duration_delta: (new.1 - new.0) - (old.1 - old.0),
            civil_start_delta: new_start - was_start,
            was_civil_duration,
            civil_duration_delta: (civil(new.1) - new_start) - was_civil_duration,
            days: new_start.div_euclid(86_400) - was_start.div_euclid(86_400),
            clock,
        })
    }

    /// Shifts one Override's RECURRENCE-ID with its Series and, when its
    /// times merely mirror the Occurrence's, its DTSTART/DTEND too.
    fn shift_override(
        component: &mut IcalCst<'static>,
        shift: &SeriesShift,
    ) -> Result<(), EditError> {
        let &SeriesShift {
            ref clock,
            civil_start_delta: civil_delta,
            civil_duration_delta: civil_dur_delta,
            was_civil_duration,
            duration_delta: elapsed_dur_delta,
            was_duration,
            ..
        } = shift;
        let rec_line = prop_line(component, "RECURRENCE-ID").ok_or(EditError::NotTimed)?;
        let rec_tzid = rec_line.param::<TZID>().map(|tzid| tzid.into_owned());
        let rec_raw = rec_line.raw_value_str().into_owned();
        let rec_identity =
            identity_of(&rec_raw, rec_tzid.as_deref(), clock).ok_or(EditError::NotTimed)?;
        // Identities move in civil seconds on the Series' clock (the
        // rule generates by civil time); instants are only the
        // formatting step back onto each line.
        let shifted = |civil: IcalRecurDateTime, delta: i64| {
            series_instant(
                IcalRecurDateTime::from_seconds(civil.seconds() + delta),
                clock,
            )
        };
        let rec_new = shifted(rec_identity, civil_delta);
        let mirrors = prop_line(component, "DTSTART")
            .and_then(|line| {
                let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
                identity_of(line.raw_value_str().as_ref(), tzid.as_deref(), clock)
            })
            .is_some_and(|identity| identity == rec_identity);
        let end_mirrors = prop_line(component, "DTEND")
            .and_then(|line| {
                let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
                identity_of(line.raw_value_str().as_ref(), tzid.as_deref(), clock)
            })
            .is_some_and(|identity| {
                identity.seconds() == rec_identity.seconds() + was_civil_duration
            });
        set_line_instant(component, "RECURRENCE-ID", rec_new, clock)?;
        if mirrors {
            set_line_instant(component, "DTSTART", rec_new, clock)?;
            if prop_line(component, "DTEND").is_some() {
                let end_line = prop_line(component, "DTEND").expect("checked above");
                let end_tzid = end_line.param::<TZID>().map(|tzid| tzid.into_owned());
                let end_identity = identity_of(
                    end_line.raw_value_str().as_ref(),
                    end_tzid.as_deref(),
                    clock,
                )
                .ok_or(EditError::NotTimed)?;
                let end_delta = if end_mirrors {
                    civil_delta + civil_dur_delta
                } else {
                    civil_delta
                };
                set_line_instant(component, "DTEND", shifted(end_identity, end_delta), clock)?;
            } else if let Some(line) = prop_line(component, "DURATION") {
                // A DURATION mirroring the Primary's follows its change;
                // the Override's own length keeps it.
                let text = line.raw_value_str();
                if let Ok(span) = text.parse::<jiff::Span>()
                    && span_total_seconds(&span) == was_duration
                {
                    let duration = was_duration + elapsed_dur_delta;
                    let all_day = prop_line(component, "DTSTART")
                        .is_some_and(|start| !start.raw_value_str().contains(['T', 't']));
                    let text = if all_day {
                        format!("P{}D", duration / 86_400)
                    } else {
                        format!("PT{duration}S")
                    };
                    set_prop(component, "DURATION", &text);
                }
            } else if was_duration == 86_400
                && elapsed_dur_delta != 0
                && prop_line(component, "DTSTART")
                    .is_some_and(|start| !start.raw_value_str().contains(['T', 't']))
            {
                component.push_line(IcalLine::text(
                    "DURATION",
                    format!("P{}D", (was_duration + elapsed_dur_delta) / 86_400),
                ));
            }
        }
        Ok(())
    }

    /// The Override components, mutable, in resource order.
    fn overrides_mut(&mut self) -> Vec<&mut IcalCst<'static>> {
        let mut vevents: Vec<&mut IcalCst<'static>> = self
            .cst
            .items
            .iter_mut()
            .filter_map(|item| match item {
                IcalItem::Component(child) if is_vevent(child) => Some(&mut **child),
                _ => None,
            })
            .collect();
        vevents.retain(|event| prop_line(event, "RECURRENCE-ID").is_some());
        vevents
    }

    /// Applies `changes` to one component (a Primary or an Override), the
    /// field half of [`Edit::Update`] and of an Occurrence edit.
    fn apply_to_component(
        clock: &Clock,
        component: &mut IcalCst<'static>,
        changes: &Changes,
    ) -> Result<(), EditError> {
        if let Some(summary) = &changes.summary {
            set_summary(component, summary);
        }
        if let Some(location) = &changes.location {
            set_location(component, location);
        }
        // On an Override a clear keeps an empty line: removing it would make
        // the Occurrence fall back to the Series' description again.
        if let Some(description) = &changes.description {
            set_description(component, description);
        }
        if let Some(categories) = &changes.categories {
            set_categories(component, categories);
            // On an Override a clear keeps an empty line: removing it would
            // make the Occurrence fall back to the Series' Categories again.
            if categories.is_empty() {
                component.push_line(IcalLine::text("CATEGORIES", ""));
            }
        }
        if let Some(class) = changes.class {
            set_class(component, class);
        }
        if let Some(transparency) = changes.transparency {
            set_transparency(component, transparency);
        }
        if let Some(reminders) = changes.reminders.as_deref() {
            set_reminders(component, reminders);
        }
        edit_attendees(component, changes);
        if let Some((start, end)) = changes.times {
            set_times(component, times_text_on(clock, component, start, end)?);
        }
        Ok(())
    }

    /// "This one" (decision #8): the fields land on the Occurrence's
    /// Override, created from the Primary when it has none yet. A new
    /// Override starts at the Occurrence's own times, so a title-only
    /// edit does not move it to the Series' first Occurrence. A resource
    /// that no longer repeats keeps its Overrides as Events of their own:
    /// an existing one is edited, but none is made from the Primary.
    pub fn apply_override(
        &mut self,
        recurrence_id: &str,
        changes: &Changes,
    ) -> Result<(), EditError> {
        if changes.kind.is_some() {
            return Err(EditError::SeriesKindChange);
        }
        if changes.recurrence.is_some() {
            return Err(EditError::RecurrenceOnOccurrence);
        }
        let mut probe = self.clone();
        probe.apply_override_inner(recurrence_id, changes)?;
        *self = probe;
        Ok(())
    }

    fn apply_override_inner(
        &mut self,
        recurrence_id: &str,
        changes: &Changes,
    ) -> Result<(), EditError> {
        if changes.times.is_some() && self.is_all_day() != changes.all_day {
            return Err(EditError::NotTimed);
        }
        let clock = self
            .clock_for(recurrence_id)
            .map_err(|_| EditError::NotTimed)?;
        if clock.unresolved {
            return Err(EditError::NotTimed);
        }
        let want = identity_of(recurrence_id, None, &clock).ok_or(EditError::NotTimed)?;
        let comp_clock = match changes.times {
            Some((start, end)) => {
                let year = IcalRecurDateTime::from_seconds(start.max(end)).year;
                self.clock_through(Some(year))
                    .map_err(|_| EditError::NotTimed)?
            }
            None => self
                .clock_for(recurrence_id)
                .map_err(|_| EditError::NotTimed)?,
        };
        let existing = self.overrides_mut().into_iter().find(|component| {
            prop_line(component, "RECURRENCE-ID").is_some_and(|line| {
                let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
                identity_of(&line.raw_value_str(), tzid.as_deref(), &clock) == Some(want)
            })
        });
        if let Some(component) = existing {
            return Self::apply_to_component(&comp_clock, component, changes);
        }
        self.check_occurrence_stands(want, &clock)?;
        let mut component = self.new_override(want, &clock)?;
        let plain = component.to_string();
        Self::apply_to_component(&comp_clock, &mut component, changes)?;
        // An edit that changes nothing about the Occurrence leaves it to the
        // Series. Without any change, an Override is what was asked for.
        if *changes != Changes::default() && component.to_string() == plain {
            return Ok(());
        }
        self.cst
            .items
            .push(IcalItem::Component(Box::new(component)));
        Ok(())
    }

    /// Whether an Override can be made for the Occurrence `want`: it must
    /// still stand in the fresh Series, not excluded meanwhile and still
    /// generated by its (possibly changed) rule or RDATEs. An existing
    /// Override wins over a coexisting EXDATE, as in expansion, so look
    /// for one first.
    fn check_occurrence_stands(
        &self,
        want: IcalRecurDateTime,
        clock: &Clock,
    ) -> Result<(), EditError> {
        // A resource that no longer repeats keeps its Overrides as Events of
        // their own: an existing one can be edited, but no Override is made
        // from the Primary any more.
        if !self.is_series() || self.excludes_identity(want, clock) {
            return Err(EditError::OccurrenceGone);
        }
        let walked = self.walk_to(want).map_err(|err| match err {
            SplitError::CutGone | SplitError::NotSeries => EditError::OccurrenceGone,
            SplitError::BadCut | SplitError::UnresolvedZone => EditError::NotTimed,
        })?;
        if walked.cut_is {
            Ok(())
        } else {
            Err(EditError::OccurrenceGone)
        }
    }

    /// The Override that says what the Series says about its Occurrence
    /// `want`, not yet part of the resource.
    fn new_override(
        &self,
        want: IcalRecurDateTime,
        clock: &Clock,
    ) -> Result<IcalCst<'static>, EditError> {
        let (primary_start, primary_end) = self.times().ok_or(EditError::NotTimed)?;
        let mut component = self.primary().ok_or(EditError::NotTimed)?.clone();
        remove_prop(&mut component, "RRULE");
        remove_prop(&mut component, "EXDATE");
        remove_prop(&mut component, "RDATE");
        let mut rec_line = prop_line(&component, "DTSTART")
            .ok_or(EditError::NotTimed)?
            .clone();
        let start = instant_of_civil(want, &rec_line, clock).ok_or(EditError::NotTimed)?;
        rec_line.name.set("RECURRENCE-ID");
        let (rec_text, _) = format_instant(start, &rec_line, clock).ok_or(EditError::NotTimed)?;
        rec_line.value.set(&[rec_text]);
        component.push_line(rec_line);
        set_line_instant(&mut component, "DTSTART", start, clock)?;
        // An RDATE period occurrence ends where its period ends, not
        // a Primary-duration after its start.
        let period_end = self.rdate_period_end(want, clock);
        if prop_line(&component, "DTEND").is_some() {
            let end = period_end.unwrap_or(start + (primary_end - primary_start));
            set_line_instant(&mut component, "DTEND", end, clock)?;
        } else if let Some(end) = period_end {
            replace_duration(&mut component, end, clock)?;
        }
        Ok(component)
    }

    /// Drop the Override naming `recurrence_id`, if any: the Occurrence
    /// is then excluded by the Primary EXDATE this adds.
    pub fn drop_override(&mut self, recurrence_id: &str) -> Result<(), EditError> {
        let clock = self
            .clock_for(recurrence_id)
            .map_err(|_| EditError::NotTimed)?;
        let Some(want) = identity_of(recurrence_id, None, &clock) else {
            return Err(EditError::NotTimed);
        };
        self.cst.items.retain(|item| match item {
            IcalItem::Component(child) if is_vevent(child) => {
                match prop_line(child, "RECURRENCE-ID") {
                    Some(line) => {
                        let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
                        identity_of(&line.raw_value_str(), tzid.as_deref(), &clock) != Some(want)
                    }
                    None => true,
                }
            }
            _ => true,
        });
        Ok(())
    }

    /// Whether both resources carry the same components: keyed by
    /// RECURRENCE-ID (the Primary under an empty key), each component's
    /// property lines compared as a sorted set — folding and property
    /// order within a component are irrelevant, but values moved
    /// between components are a different resource.
    pub fn same_components(&self, other: &EventResource) -> bool {
        fn keyed(event: &EventResource) -> std::collections::HashMap<String, Vec<String>> {
            let mut map = std::collections::HashMap::new();
            for component in event.vevents() {
                let key = prop_line(component, "RECURRENCE-ID")
                    .map(|line| line.raw_value_str().into_owned())
                    .unwrap_or_default();
                let mut lines: Vec<String> = String::from_utf8_lossy(&component.to_bytes())
                    .lines()
                    .map(|line| line.trim().to_owned())
                    .collect();
                lines.sort();
                map.insert(key, lines);
            }
            map
        }
        keyed(self) == keyed(other)
    }

    /// Whether any Primary EXDATE names the identity `want`.
    fn excludes_identity(&self, want: IcalRecurDateTime, clock: &Clock) -> bool {
        self.primary().is_some_and(|primary| {
            primary.items.iter().any(|item| match item {
                IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case("EXDATE") => {
                    let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
                    line.raw_value_str().split(',').any(|value| {
                        identity_of(value.trim(), tzid.as_deref(), clock) == Some(want)
                    })
                }
                _ => false,
            })
        })
    }

    /// "This one" deleted (decision #8): on a Series any Override for the
    /// Occurrence goes and the Primary excludes it; excluding twice adds one
    /// EXDATE. A resource that no longer repeats has no rule to exclude from:
    /// only the Override component goes, leaving the former Primary, and
    /// repeating the delete changes nothing more.
    pub fn exclude_occurrence(&mut self, recurrence_id: &str) -> Result<(), EditError> {
        self.updating_meeting(None, |event| event.exclude_component(recurrence_id))
    }

    fn exclude_component(&mut self, recurrence_id: &str) -> Result<(), EditError> {
        if !self.is_series() {
            // A resource that no longer repeats keeps its Overrides as Events
            // of their own: deleting one card removes that component only,
            // leaving the former Primary.
            let mut probe = self.clone();
            probe.drop_override(recurrence_id)?;
            *self = probe;
            return Ok(());
        }
        let mut probe = self.clone();
        probe.exclude_inner(recurrence_id)?;
        *self = probe;
        Ok(())
    }

    fn exclude_inner(&mut self, recurrence_id: &str) -> Result<(), EditError> {
        let clock = self
            .clock_for(recurrence_id)
            .map_err(|_| EditError::NotTimed)?;
        if clock.unresolved {
            return Err(EditError::NotTimed);
        }
        let want = identity_of(recurrence_id, None, &clock).ok_or(EditError::NotTimed)?;
        self.drop_override(recurrence_id)?;
        let primary_line = self
            .primary()
            .and_then(|primary| prop_line(primary, "DTSTART"))
            .ok_or(EditError::NotTimed)?
            .clone();
        let excluded = self.primary().is_some_and(|primary| {
            primary.items.iter().any(|item| match item {
                IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case("EXDATE") => {
                    let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
                    line.raw_value_str().split(',').any(|value| {
                        identity_of(value.trim(), tzid.as_deref(), &clock) == Some(want)
                    })
                }
                _ => false,
            })
        });
        if excluded {
            return Ok(());
        }
        let instant = instant_of_civil(want, &primary_line, &clock).ok_or(EditError::NotTimed)?;
        let (text, drop_zone) =
            format_instant(instant, &primary_line, &clock).ok_or(EditError::NotTimed)?;
        let mut line = primary_line;
        line.name.set("EXDATE");
        line.value.set(&[text]);
        if drop_zone {
            line.params
                .retain(|param| !param.name.get().eq_ignore_ascii_case("TZID"));
        }
        self.primary_mut().push_line(line);
        Ok(())
    }

    /// The Primary's new DTSTART and end texts for `start`..`end`, each in
    /// its line's written form.
    fn times_text(&self, start: i64, end: i64) -> Result<((String, bool), End), EditError> {
        let primary = self.primary().ok_or(EditError::NotTimed)?;
        let year = IcalRecurDateTime::from_seconds(start.max(end)).year;
        let clock = self
            .clock_through(Some(year))
            .map_err(|_| EditError::NotTimed)?;
        times_text_on(&clock, primary, start, end)
    }

    /// Whether the Primary starts in Floating time: a date-time with
    /// neither a TZID nor UTC's `Z`.
    pub fn is_floating(&self) -> bool {
        self.edited()
            .and_then(|primary| prop_line(primary, "DTSTART"))
            .is_some_and(|line| {
                let text = line.raw_value_str();
                text.contains(['T', 't'])
                    && !text.trim().ends_with(['Z', 'z'])
                    && line.param::<TZID>().is_none()
            })
    }

    /// Whether the Series names its Occurrences by DATE: its Primary starts
    /// on one, or, with no Primary, its Overrides' RECURRENCE-IDs are dates
    /// (they take the Series' DTSTART form, RFC 5545 3.8.4.4). An Override
    /// moved to an All-day date does not change it.
    fn names_dates(&self) -> bool {
        match self.primary() {
            Some(primary) => prop_line(primary, "DTSTART")
                .is_some_and(|line| !line.raw_value_str().contains(['T', 't'])),
            None => self
                .vevents()
                .find_map(|event| prop_line(event, "RECURRENCE-ID"))
                .is_some_and(|line| !line.raw_value_str().contains(['T', 't'])),
        }
    }

    /// Whether the Primary starts with a DATE rather than a date-time.
    pub fn is_all_day(&self) -> bool {
        self.edited()
            .and_then(|primary| prop_line(primary, "DTSTART"))
            .is_some_and(|line| !line.raw_value_str().contains(['T', 't']))
    }

    /// The first Occurrence the Event has, as the week view would place it:
    /// the recurrence set's earliest in time, Overrides and exclusions
    /// included. Searched outward from DTSTART, so a normal Event costs one
    /// narrow window and a pathological rule stays bounded.
    pub fn first_occurrence(&self, display: &TimeZone) -> Option<When> {
        // Without a Primary (an invitation to single Occurrences) only the
        // Overrides name a start.
        let start = match self.times() {
            Some((start, _)) => start,
            None => self
                .vevents()
                .filter_map(|component| civil_of(component, "DTSTART"))
                .map(|civil| civil.seconds())
                .min()?,
        };
        // An RDATE or an Override can place an instance before DTSTART, however
        // far: the earliest civil value the set names is a floor no instant
        // starts before it by more than a day's zone offset. From there the
        // search widens in steps, so an ordinary Event pays two hours and an
        // excluded floor still finds the next Occurrence.
        let floor = self.earliest_named(start);
        for reach in [2 * 3_600_i64, 2 * 86_400, 366 * 86_400] {
            let from = Timestamp::from_second(floor.saturating_sub(2 * 86_400)).ok()?;
            let to = Timestamp::from_second(floor.saturating_add(reach)).ok()?;
            // `placed` sorts by start, so this is the earliest in the window.
            if let Some(placed) = self.placed(from..to, display).into_iter().next() {
                return Some(placed.occurrence.when);
            }
        }
        None
    }

    /// The earliest civil second the recurrence set names (DTSTART, RDATEs or
    /// Override starts), `fallback` when the set can't be read: a lower bound
    /// for every instant the Event has, up to a zone offset.
    fn earliest_named(&self, fallback: i64) -> i64 {
        let Ok(clock) = self.clock_through(None) else {
            return fallback;
        };
        let cal = self.cst.decode();
        let set = IcalRecurSet::of_uid_in(&cal.components, &self.uid, &clock.zones);
        set.start
            .into_iter()
            .chain(set.dates.iter().copied())
            .chain(set.overrides.iter().map(|over| over.start))
            .map(|at| at.seconds())
            .min()
            .unwrap_or(fallback)
    }

    /// The Primary's start and end as instants (Unix seconds), read on
    /// each line's own clock: what an [`Edit::Update`] of times wrote.
    pub fn times(&self) -> Option<(i64, i64)> {
        let primary = self.edited()?;
        let start_line = prop_line(primary, "DTSTART")?;
        // Through the later of the two years, as times_text wrote them.
        let year = ["DTSTART", "DTEND"]
            .iter()
            .filter_map(|name| civil_of(primary, name))
            .map(|civil| civil.year)
            .max()?;
        let clock = self.clock_through(Some(year)).ok()?;
        let start = instant_of(start_line, &clock)?;
        let end = match prop_line(primary, "DTEND") {
            Some(end_line) => instant_of(end_line, &clock)?,
            None => match prop_line(primary, "DURATION") {
                // RFC 5545 3.6.1: without DTEND or DURATION an All-day Event
                // lasts one day and a timed one ends when it starts.
                None if self.is_all_day() => start + 86_400,
                None => start,
                Some(line) => {
                    let duration = line.raw_value_str();
                    let span: jiff::Span = duration.trim().parse().ok()?;
                    let seconds = if self.is_all_day() {
                        span_total_seconds(&span)
                    } else {
                        span.total(jiff::Unit::Second).ok()? as i64
                    };
                    start.saturating_add(seconds)
                }
            },
        };
        Some((start, end))
    }

    /// The Override component naming `recurrence_id`, if any: the
    /// component whose own properties a per-Occurrence read prefers.
    fn occurrence(&self, recurrence_id: &str) -> Option<&IcalCst<'static>> {
        if recurrence_id.is_empty() {
            return None;
        }
        // A UTC Series' identities are told without the `Z` the Override
        // writes.
        let wanted = recurrence_id.trim().trim_end_matches(['Z', 'z']);
        self.vevents().find(|event| {
            prop_line(event, "RECURRENCE-ID").is_some_and(|line| {
                let value = line.raw_value_str();
                let written = value.trim().trim_end_matches(['Z', 'z']);
                written.eq_ignore_ascii_case(wanted)
                    // A midnight timed Occurrence is addressed by its bare
                    // date from Reminder expansion; the Override keeps the
                    // full date-time.
                    || (wanted.len() == 8
                        && written.len() > 8
                        && written.starts_with(wanted)
                        && written
                            .get(9..)
                            .is_some_and(|time| time.starts_with("000000")))
            })
        })
    }

    /// The SUMMARY text of the Occurrence `recurrence_id` names (its
    /// Override's when it has one), or of the Primary when it is empty.
    pub fn occurrence_summary(&self, recurrence_id: &str) -> Option<String> {
        self.occurrence(recurrence_id)
            .or_else(|| self.edited())?
            .prop::<SUMMARY>()
            .map(|summary| summary.0.into_owned())
    }

    /// The LOCATION text of the Occurrence `recurrence_id` names (its
    /// Override's when it has one), or of the Primary when it is empty.
    pub fn location(&self, recurrence_id: &str) -> Option<String> {
        self.occurrence(recurrence_id)
            .or_else(|| self.edited())?
            .prop::<LOCATION>()
            .map(|location| location.0.into_owned())
    }

    /// The CATEGORIES of the Occurrence `recurrence_id` names: its
    /// Override's when it carries the property, else the Primary's. Every
    /// CATEGORIES line is flattened, trimmed, emptied and de-duplicated
    /// case-insensitively (the first spelling wins), in written order.
    pub fn categories(&self, recurrence_id: &str) -> Vec<String> {
        match self.occurrence(recurrence_id) {
            Some(component) if prop_line(component, "CATEGORIES").is_some() => {
                categories_in(component)
            }
            Some(_) => self.primary().map(categories_in).unwrap_or_default(),
            None => self.edited().map(categories_in).unwrap_or_default(),
        }
    }

    /// The effective CLASS of the Occurrence `recurrence_id` names: its
    /// Override's own CLASS when that writes one, else the Primary's, else
    /// Public. A value tca does not know reads as Confidential.
    pub fn class(&self, recurrence_id: &str) -> EventClass {
        match self.occurrence(recurrence_id) {
            Some(component) => class_in(component)
                .or_else(|| self.primary().and_then(class_in))
                .unwrap_or_default(),
            None => self.edited().and_then(class_in).unwrap_or_default(),
        }
    }

    /// The effective TRANSP of the Occurrence `recurrence_id` names: its
    /// Override's own value when that writes one, else the Primary's, else
    /// Busy. A value tca does not know reads as Busy.
    pub fn transparency(&self, recurrence_id: &str) -> EventTransparency {
        match self.occurrence(recurrence_id) {
            Some(component) => transparency_in(component)
                .or_else(|| self.primary().and_then(transparency_in))
                .unwrap_or_default(),
            None => self.edited().and_then(transparency_in).unwrap_or_default(),
        }
    }

    /// Every Category any component of the resource carries: what Accounts
    /// lists as known, Overrides included. Duplicates collapse case aside.
    pub fn all_categories(&self) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        for component in self.vevents() {
            for category in categories_in(component) {
                if !found
                    .iter()
                    .any(|seen| seen.eq_ignore_ascii_case(&category))
                {
                    found.push(category);
                }
            }
        }
        found
    }

    /// The DESCRIPTION text of the Occurrence `recurrence_id` names (its
    /// Override's when it has one), or of the Primary when it is empty.
    pub fn description(&self, recurrence_id: &str) -> Option<String> {
        let component = self.occurrence(recurrence_id);
        // The Override's own line when it has one, else the Series'. An
        // explicit blank line means the user cleared it: no fallback.
        // Whitespace-only counts as blank, on either path.
        match component.and_then(|component| component.prop::<DESCRIPTION>()) {
            Some(line) if line.0.trim().is_empty() => None,
            Some(line) => Some(line.0.into_owned()),
            None => {
                // A named Override falls back to the Primary only. Without
                // one, edited() would be a sibling Override, not a Series.
                let fallback = match component {
                    Some(_) => self.primary(),
                    None => self.edited(),
                };
                fallback?
                    .prop::<DESCRIPTION>()
                    .map(|description| description.0.into_owned())
                    .filter(|description| !description.trim().is_empty())
            }
        }
    }

    /// Whether this is an Invitation to `me`: organized by someone else,
    /// naming attendees, and (when `me` tells) naming the user among them.
    /// Every component counts, Overrides included, since the resource is
    /// deleted whole; a component organized by the user refuses it.
    /// Without an address to tell the user by, any organized Event with
    /// attendees counts as one.
    pub fn is_invitation(&self, me: &[String]) -> bool {
        let mut organized = false;
        let mut has_attendees = false;
        let mut names_me = me.is_empty();
        for event in self.vevents() {
            let people = people_in(event);
            let Some(organizer) = people.organizer else {
                continue;
            };
            organized = true;
            if organizer.is_me(me) {
                return false;
            }
            has_attendees |= !people.attendees.is_empty();
            names_me |= people.attendees.iter().any(|one| one.is_me(me));
        }
        organized && has_attendees && names_me
    }

    /// Every organizer and attendee the components name, Overrides included.
    pub(crate) fn all_people(&self) -> impl Iterator<Item = Party> {
        self.vevents().flat_map(|component| {
            let people = people_in(component);
            people.organizer.into_iter().chain(people.attendees)
        })
    }

    /// Every ORGANIZER the components name, in their order.
    pub(crate) fn organizers(&self) -> Vec<Party> {
        self.vevents()
            .filter_map(|event| people_in(event).organizer)
            .collect()
    }

    /// Whether the Event is another organizer's meeting, so its fields are
    /// not the user's to change: it has an organizer and attendees to tell,
    /// and `me` does not organize every component that names an organizer.
    /// Without an address to tell the user by, any such Event counts as
    /// another's. Only a Reply, a Reminder and its delete as a whole may
    /// still be written.
    pub fn organized_by_another(&self, me: &[String]) -> bool {
        self.organizer_with_attendees()
            && self
                .organizers()
                .iter()
                .any(|organizer| !organizer.is_me(me))
    }

    /// Whether `changes` would invite somebody to an Event that names
    /// another organizer, even one that has no attendees yet.
    pub(crate) fn invites_for_another(&self, changes: Option<&Changes>, me: &[String]) -> bool {
        changes.is_some_and(Changes::invites)
            && self
                .organizers()
                .iter()
                .any(|organizer| !organizer.is_me(me))
    }

    /// Whether `changes` name another Event than this one.
    pub(crate) fn replaced_for(&self, changes: Option<&Changes>) -> bool {
        changes
            .and_then(|changes| changes.event_uid.as_deref())
            .is_some_and(|uid| uid != self.uid())
    }

    /// Whether the Event is a meeting the user, known by `me`, organizes.
    pub fn organized_by_me(&self, me: &[String]) -> bool {
        self.organizer_with_attendees() && !self.organized_by_another(me)
    }

    /// Whether the Event is a meeting: it has an organizer and attendees to
    /// tell, whoever organizes it.
    pub fn organizer_with_attendees(&self) -> bool {
        self.vevents().any(|event| {
            let people = people_in(event);
            people.organizer.is_some() && !people.attendees.is_empty()
        })
    }

    /// The Series' clock, from its Primary's DTSTART, with zone
    /// definitions loaded through the cut's year: a zone completed
    /// only to DTSTART + a few years would hold its last offset past
    /// that horizon and convert distant cuts wrongly.
    fn clock_for(&self, at: &str) -> Result<Clock, SplitError> {
        let cut_year = at.get(..4).and_then(|digits| digits.parse::<i32>().ok());
        self.clock_through(cut_year)
    }

    /// The Series' clock with zone definitions loaded through `year`
    /// (plus margin): conversions at that horizon are true transitions,
    /// not a held last offset.
    fn clock_through(&self, year: Option<i32>) -> Result<Clock, SplitError> {
        let primary = self.primary().ok_or(SplitError::NotSeries)?;
        let cal = self.cst.decode();
        let start_year = civil_of(primary, "DTSTART").map_or(9999, |start| start.year);
        let through = start_year
            .max(year.unwrap_or(i32::MIN))
            .saturating_add(2)
            .clamp(1970, 9999);
        let zones = tzdb::zones(&cal.components, through);
        clock_of(primary, &zones).ok_or(SplitError::NotSeries)
    }

    /// The Primary VEVENT, the one without a RECURRENCE-ID; a resource
    /// holding only Overrides offers its first as the stand-in.
    fn primary(&self) -> Option<&IcalCst<'static>> {
        let mut vevents = self.vevents();
        let first = vevents.next()?;
        if has_recurrence_id(first) {
            vevents.find(|event| !has_recurrence_id(event))
        } else {
            Some(first)
        }
    }

    /// The component an [`Edit::Update`] writes: the Primary, or the first
    /// Override of a resource holding only Overrides (as `primary_mut`).
    fn edited(&self) -> Option<&IcalCst<'static>> {
        self.primary().or_else(|| self.vevents().next())
    }

    /// The Primary's DTSTART, civil as written.
    fn series_start(&self) -> i64 {
        self.primary()
            .and_then(|primary| civil_of(primary, "DTSTART"))
            .map_or(0, |start| start.seconds())
    }

    /// The first video meeting link in the CONFERENCE, URL, LOCATION or
    /// DESCRIPTION of the Occurrence `recurrence_id` names (its Override's
    /// when it has one), or of the Primary when it is empty; else the one in
    /// the Description it inherits.
    pub fn meeting_url(&self, recurrence_id: &str) -> Option<String> {
        self.occurrence(recurrence_id)
            .or_else(|| self.edited())?
            .items
            .iter()
            .find_map(|item| match item {
                IcalItem::Prop(line)
                    if ["CONFERENCE", "URL", "LOCATION", "DESCRIPTION"]
                        .iter()
                        .any(|name| line.name.get().eq_ignore_ascii_case(name)) =>
                {
                    meeting_link(&unescape_text(&line.raw_value_str()))
                }
                _ => None,
            })
            .or_else(|| meeting_link(&self.description(recurrence_id)?))
    }

    fn vevents(&self) -> impl Iterator<Item = &IcalCst<'static>> {
        self.cst.items.iter().filter_map(|item| match item {
            IcalItem::Component(child) if is_vevent(child) => Some(&**child),
            _ => None,
        })
    }

    /// Walks the Series' occurrence set in identity order up to `cut`.
    fn walk_to(&self, cut: IcalRecurDateTime) -> Result<WalkTo, SplitError> {
        let cal = self.cst.decode();
        let zones = tzdb::zones(&cal.components, cut.year + 1);
        let set = IcalRecurSet::of_uid_in(&cal.components, &self.uid, &zones);
        if set.start.is_none() {
            return Err(SplitError::NotSeries);
        }
        let mut found = WalkTo {
            last: None,
            before: 0,
            cut_is: false,
            at_or_after: false,
            next_rule: None,
            last_rule: None,
        };
        // A rule's COUNT counts the instances it generates, excluded
        // ones included: recounting the tail from the visible expansion
        // would hand it Occurrences the original rule never yielded
        // (an EXDATE before the cut spending one of the count here).
        let series_zone = match &set.zone {
            ical::recur::set::IcalRecurZone::Tz(id) => {
                zones.iter().find(|zone| &zone.id == id).cloned()
            }
            _ => None,
        };
        let (rule_before, next_rule, last_rule) = rule_walk(&set, cut, series_zone.as_ref());
        found.next_rule = next_rule;
        found.last_rule = last_rule;
        let mut visible_before = 0;
        // Zoned, like the timeline: a nonexistent local time in a DST
        // gap is not an Occurrence (and spends no COUNT slot), so the
        // civil walk would exhaust COUNT early and lose later cuts.
        let visible = match &series_zone {
            Some(zone) => set.expand_in_zone(zone),
            None => set.expand(),
        };
        for occurrence in visible {
            match occurrence.id.cmp(&cut) {
                std::cmp::Ordering::Less => {
                    found.last = Some(occurrence.id);
                    visible_before += 1;
                }
                std::cmp::Ordering::Equal => {
                    found.cut_is = true;
                    found.at_or_after = true;
                    break;
                }
                std::cmp::Ordering::Greater => {
                    found.at_or_after = true;
                    break;
                }
            }
        }
        found.before = if set.rules.is_empty() {
            visible_before
        } else {
            rule_before
        };
        Ok(found)
    }

    /// The Override component naming `recurrence_id`, if the resource
    /// has one: a scoped Reply's target component.
    fn occurrence_mut(&mut self, recurrence_id: &str) -> Option<&mut IcalCst<'static>> {
        let mut vevents: Vec<&mut IcalCst<'static>> = self
            .cst
            .items
            .iter_mut()
            .filter_map(|item| match item {
                IcalItem::Component(child) if is_vevent(child) => Some(&mut **child),
                _ => None,
            })
            .collect();
        let at = vevents.iter().position(|event| {
            prop_line(event, "RECURRENCE-ID").is_some_and(|line| {
                line.raw_value_str()
                    .trim()
                    .eq_ignore_ascii_case(recurrence_id.trim())
            })
        })?;
        Some(vevents.swap_remove(at))
    }

    /// The VEVENT an edit goes to: the one-off Event's or the Series' (the
    /// one without a RECURRENCE-ID), else the first Override, for a resource
    /// holding only Overrides, such as an Invitation to one Occurrence.
    fn primary_mut(&mut self) -> &mut IcalCst<'static> {
        let mut vevents: Vec<_> = self
            .cst
            .items
            .iter_mut()
            .filter_map(|item| match item {
                IcalItem::Component(child)
                    if child.begin.as_ref().is_some_and(|begin| {
                        begin.raw_value_str().eq_ignore_ascii_case("VEVENT")
                    }) =>
                {
                    Some(&mut **child)
                }
                _ => None,
            })
            .collect();
        let at = vevents
            .iter()
            .position(|event| event.prop::<RECURRENCE_ID>().is_none())
            .unwrap_or(0);
        vevents.swap_remove(at)
    }
}

/// Whether the bytes are a readable task-only resource: they parse as
/// iCalendar, hold a VTODO and hold no VEVENT. Component structure
/// decides, never substring search: a `SUMMARY:BEGIN:VEVENT` is still a
/// task, and free text mentioning a VTODO is not one. Unparsable bytes
/// are not tasks — they fail loudly where they are stored.
pub fn is_task_only(raw: &[u8]) -> bool {
    let Ok(cst) = IcalCst::parse(raw) else {
        return false;
    };
    let cal = cst.decode();
    // Both scans start fresh: one shared iterator would hide a VEVENT that
    // travels before the first VTODO.
    let has_kind = |wanted: fn(&IcalComponentKind) -> bool| {
        cal.components.iter().any(
            |component| matches!(&component.name, IcalComponentName::Kind(kind) if wanted(kind)),
        )
    };
    has_kind(|kind| matches!(kind, IcalComponentKind::VTodo))
        && !has_kind(|kind| matches!(kind, IcalComponentKind::VEvent))
}

/// Something a calendar file held that importing leaves out, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportSkip {
    /// What it was called, when that is known.
    pub summary: Option<String>,
    /// Why it is not imported, phrased for the user.
    pub reason: String,
}

/// A calendar file read into importable Events (RFC 4791 4.1 resources: one
/// per UID, each with its Overrides) and what could not be imported.
#[derive(Debug, Default)]
pub struct CalendarImport {
    /// One resource per UID, each already parsed as a synced copy is.
    pub events: Vec<EventResource>,
    pub skipped: Vec<ImportSkip>,
}

/// The text of a calendar file: UTF-8 (an optional BOM allowed) as is,
/// UTF-16 decoded when its BOM says so. The parser proper still only sees
/// UTF-8.
fn calendar_text(raw: &[u8]) -> Result<Cow<'_, str>, ParseError> {
    let unreadable = || ParseError("the file is not UTF-8 or UTF-16 text".into());
    match raw {
        [0xFF, 0xFE, rest @ ..] => decode_utf16(rest, u16::from_le_bytes)
            .map(Cow::Owned)
            .ok_or_else(unreadable),
        [0xFE, 0xFF, rest @ ..] => decode_utf16(rest, u16::from_be_bytes)
            .map(Cow::Owned)
            .ok_or_else(unreadable),
        _ => {
            let text = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(raw);
            std::str::from_utf8(text)
                .map(Cow::Borrowed)
                .map_err(|_| unreadable())
        }
    }
}

/// UTF-16 bytes as text, `None` when they are not a whole number of code
/// units or hold an unpaired surrogate.
fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    char::decode_utf16(pairs.iter().copied().map(unit))
        .collect::<Result<String, _>>()
        .ok()
}

/// A calendar file read and grouped, before import or a feed refresh decides
/// what to make of it.
struct CalendarRead {
    /// Lines a recovering parse had to drop.
    problems: Vec<String>,
    /// The calendar-level `METHOD`, as written.
    method: Option<String>,
    /// The calendar's published name (`X-WR-CALNAME`), trimmed.
    name: Option<String>,
    /// One entry per UID, in the order the file first names it: the
    /// resource, or why it can't be read.
    groups: Vec<Result<EventResource, ImportSkip>>,
    /// The SUMMARY of each VEVENT without a UID.
    uidless: Vec<Option<String>>,
    /// Non-Event components (not VTIMEZONE): name and SUMMARY.
    others: Vec<(String, Option<String>)>,
}

/// Parses a calendar file and groups its VEVENTs by UID: each UID's
/// VEVENTs become one resource with every VTIMEZONE of the file and no
/// calendar-level `METHOD` (message metadata, not Event data).
fn read_calendar(raw: &[u8]) -> Result<CalendarRead, ParseError> {
    let text = calendar_text(raw)?;
    let mut problems = Vec::new();
    let cst = match IcalCst::parse(text.as_bytes()) {
        Ok(cst) => cst,
        // One unreadable line must not cost the file's other Events: recover,
        // but only take the recovered calendar when it holds an Event at all,
        // so garbage text is still refused. The broken group fails its own
        // EventResource::parse later and is reported there; a line outside
        // any group is reported from the recovery problems.
        Err(err) => {
            let recovery = IcalCst::parse_recovering(text.as_bytes());
            match recovery.calendars.into_iter().next() {
                Some(cst) if cst.items.iter().any(holds_vevent) => {
                    problems.extend(recovery.problems.into_iter().map(|p| p.to_string()));
                    cst
                }
                _ => return Err(ParseError(err.to_string())),
            }
        }
    };
    let cal = cst.decode();
    let text_prop = |wanted: &str| {
        cal.props.iter().find_map(|prop| {
            if !prop.name.eq_ignore_ascii_case(wanted) {
                return None;
            }
            match &prop.value {
                IcalValue::Text(text) => Some(text.0.to_string()),
                _ => None,
            }
        })
    };
    let method = text_prop("METHOD");
    // ical-rs keeps an extension's value raw: read it as TEXT here.
    let name = prop_line(&cst, "X-WR-CALNAME")
        .map(|line| unescape_text(&line.raw_value_str()).trim().to_owned())
        .filter(|name| !name.is_empty());

    // One UID's VEVENTs stay together, in the order the file first names it.
    let mut grouped: Vec<(String, Vec<&IcalCst<'_>>)> = Vec::new();
    let mut timezones: Vec<&IcalCst<'_>> = Vec::new();
    let mut others: Vec<(String, Option<String>)> = Vec::new();
    let mut uidless = Vec::new();
    for item in &cst.items {
        let IcalItem::Component(component) = item else {
            continue;
        };
        let Some(begin) = component.begin.as_ref() else {
            continue;
        };
        let name = begin.raw_value_str();
        if name.eq_ignore_ascii_case("VTIMEZONE") {
            timezones.push(component);
            continue;
        }
        if !name.eq_ignore_ascii_case("VEVENT") {
            others.push((name.to_string(), raw_summary(component)));
            continue;
        }
        match prop_line(component, "UID")
            .map(|line| line.raw_value_str().trim().to_owned())
            .filter(|uid| !uid.is_empty())
        {
            Some(uid) => match grouped.iter_mut().find(|(seen, _)| *seen == uid) {
                Some((_, components)) => components.push(component),
                None => grouped.push((uid, vec![component])),
            },
            None => uidless.push(raw_summary(component)),
        }
    }

    let version = prop_line(&cst, "VERSION").cloned();
    let prodid = prop_line(&cst, "PRODID").cloned();
    let calscale = prop_line(&cst, "CALSCALE").cloned();
    let mut groups = Vec::new();
    for (_, components) in grouped {
        let mut split = IcalCst::empty("VCALENDAR");
        split.items.push(IcalItem::Prop(
            version
                .clone()
                .unwrap_or_else(|| IcalLine::text("VERSION", "2.0")),
        ));
        split.items.push(IcalItem::Prop(
            prodid
                .clone()
                .unwrap_or_else(|| IcalLine::text("PRODID", "-//tca//tca//EN")),
        ));
        if let Some(calscale) = &calscale {
            split.items.push(IcalItem::Prop(calscale.clone()));
        }
        for zone in &timezones {
            split
                .items
                .push(IcalItem::Component(Box::new((*zone).clone())));
        }
        for component in &components {
            split
                .items
                .push(IcalItem::Component(Box::new((*component).clone())));
        }
        groups.push(match EventResource::parse(split.to_bytes()) {
            // An Event with no readable start cannot be placed in a calendar.
            Ok(resource) if resource.times().is_some() => Ok(resource),
            Ok(resource) => Err(ImportSkip {
                summary: resource.summary(),
                reason: "this Event has no readable start".into(),
            }),
            Err(err) => Err(ImportSkip {
                summary: raw_summary(components[0]),
                reason: format!("this Event can't be read: {err}"),
            }),
        });
    }
    Ok(CalendarRead {
        problems,
        method,
        name,
        groups,
        uidless,
        others,
    })
}

/// Reads a calendar file (`.ics`) into importable Events: each UID's VEVENTs
/// become one resource, keeping the file's VEVENTs and every VTIMEZONE, with
/// the calendar-level `METHOD` dropped (it is message metadata, not Event
/// data). Non-Event components and groups that can't be read are reported in
/// `skipped`, never silently lost.
pub fn import_calendar(raw: &[u8]) -> Result<CalendarImport, ParseError> {
    let read = read_calendar(raw)?;
    if let Some(method) = read.method
        && !method.eq_ignore_ascii_case("PUBLISH")
        && !method.eq_ignore_ascii_case("REQUEST")
    {
        return Ok(CalendarImport {
            events: Vec::new(),
            skipped: vec![ImportSkip {
                summary: None,
                reason: format!(
                    "This is a calendar message ({method}), not a file that adds Events"
                ),
            }],
        });
    }
    let mut skipped: Vec<ImportSkip> = read
        .problems
        .into_iter()
        .map(|problem| ImportSkip {
            summary: None,
            reason: format!("a line the file holds can't be read: {problem}"),
        })
        .collect();
    skipped.extend(read.uidless.into_iter().map(|summary| ImportSkip {
        summary,
        reason: "an Event without a UID can't be imported".into(),
    }));
    let groups = read.groups;
    let others = read.others;
    if groups.is_empty() && others.is_empty() && skipped.is_empty() {
        skipped.push(ImportSkip {
            summary: None,
            reason: "The file holds no Events".into(),
        });
    }
    if groups.is_empty() && !others.is_empty() {
        let only_tasks = others
            .iter()
            .all(|(name, _)| name.eq_ignore_ascii_case("VTODO"));
        skipped.push(ImportSkip {
            summary: None,
            reason: if only_tasks {
                "The file holds no Events, only tasks".into()
            } else {
                "The file holds no Events".into()
            },
        });
    }
    if !groups.is_empty() {
        for (name, summary) in others {
            skipped.push(ImportSkip {
                summary,
                reason: format!("{} can't be imported", component_words(&name)),
            });
        }
    }
    let mut events = Vec::new();
    for group in groups {
        match group {
            Ok(resource) => events.push(resource),
            Err(skip) => skipped.push(skip),
        }
    }
    Ok(CalendarImport { events, skipped })
}

/// A feed's body read as a calendar snapshot (a Subscription refresh).
#[derive(Debug)]
pub struct FeedSnapshot {
    /// The published name (`X-WR-CALNAME`), when the feed gives one.
    pub name: Option<String>,
    /// One resource per UID, grouped as import groups them.
    pub events: Vec<EventResource>,
    /// Every Event group was readable. When not, the readable ones still
    /// apply, but nothing absent may be forgotten: a parse failure must
    /// never delete an Event.
    pub complete: bool,
}

/// Why a feed body is not a snapshot.
#[derive(Debug)]
pub enum SnapshotError {
    /// Not a readable iCalendar document at all.
    NotCalendar(ParseError),
    /// A calendar message (`METHOD` other than `PUBLISH`), never a whole
    /// calendar: applying it would empty the Calendar.
    Message(String),
}

/// Reads a feed body as a whole-calendar snapshot. An absent `METHOD` and
/// `PUBLISH` are snapshots; any other `METHOD` is a message and refused.
/// Non-Event components (VTODO, VJOURNAL, VFREEBUSY) are ignored, not
/// errors; an Event that can't be read leaves the snapshot incomplete.
pub fn feed_snapshot(raw: &[u8]) -> Result<FeedSnapshot, SnapshotError> {
    let read = read_calendar(raw).map_err(SnapshotError::NotCalendar)?;
    if let Some(method) = read.method
        && !method.eq_ignore_ascii_case("PUBLISH")
    {
        return Err(SnapshotError::Message(method));
    }
    let mut complete = read.problems.is_empty() && read.uidless.is_empty();
    let mut events = Vec::new();
    for group in read.groups {
        match group {
            Ok(resource) => events.push(resource),
            Err(_) => complete = false,
        }
    }
    Ok(FeedSnapshot {
        name: read.name,
        events,
        complete,
    })
}

/// Whether a calendar-level item is a VEVENT component.
fn holds_vevent(item: &IcalItem<'_>) -> bool {
    matches!(item, IcalItem::Component(child)
        if child.begin.as_ref().is_some_and(|begin| begin.raw_value_str().eq_ignore_ascii_case("VEVENT")))
}

/// A component's SUMMARY as written, trimmed, if it has one.
fn raw_summary(component: &IcalCst<'_>) -> Option<String> {
    prop_line(component, "SUMMARY")
        .map(|line| line.raw_value_str().trim().to_owned())
        .filter(|summary| !summary.is_empty())
}

/// What a non-Event component is, for a skip reason.
fn component_words(name: &str) -> String {
    if name.eq_ignore_ascii_case("VTODO") {
        "a task".into()
    } else if name.eq_ignore_ascii_case("VJOURNAL") {
        "a journal entry".into()
    } else if name.eq_ignore_ascii_case("VFREEBUSY") {
        "free/busy data".into()
    } else {
        format!("a {name} component")
    }
}

/// One day, in civil seconds: the day before a start is a start minus one.
const DAY_SECONDS: i64 = 86_400;

/// What a walk up to a cut found.
struct WalkTo {
    /// The identity of the last Occurrence before the cut.
    last: Option<IcalRecurDateTime>,
    /// How many Occurrences precede the cut.
    before: u32,
    /// Whether the cut itself is one the Series generates.
    cut_is: bool,
    /// Whether anything happens at or after the cut.
    at_or_after: bool,
    /// The last identity the rules generate before the cut, if any:
    /// the head's bound comes from the rule alone, never from an
    /// RDATE the merged set happens to place last.
    last_rule: Option<IcalRecurDateTime>,
    /// The first identity the rules generate at or after the cut, if
    /// any: the tail's DTSTART, preserving the rule's phase when the
    /// cut itself came from an RDATE between rule Occurrences.
    next_rule: Option<IcalRecurDateTime>,
}

/// How a Series' Primary writes its DTSTART: which clock its identities are
/// told on, and whether they are dates.
struct Clock {
    /// The DTSTART's zone as the resource defines it — embedded
    /// VTIMEZONE or database — so partitioning converts exactly as
    /// expansion does, custom TZIDs included. `None` for UTC-form and
    /// floating starts.
    zone: Option<IcalTz>,
    /// Every zone the resource names, for telling other values' TZIDs.
    zones: Vec<IcalTz>,
    /// The DTSTART ends in `Z`: identities are the UTC wall clock.
    utc: bool,
    /// An All-day Series: identities are dates.
    date: bool,
    /// DTSTART carries a TZID no zone in the resource (or the database)
    /// defines. Such a Series cannot be partitioned safely: its clock
    /// is neither the zone it names nor floating time.
    unresolved: bool,
}

/// The Series' clock, from its Primary's DTSTART line.
fn clock_of(component: &IcalCst<'_>, zones: &[IcalTz]) -> Option<Clock> {
    let line = prop_line(component, "DTSTART")?;
    let text = line.raw_value_str();
    let tzid = line.param::<TZID>();
    let zone = tzid
        .as_ref()
        .and_then(|tzid| zones.iter().find(|zone| zone.id == tzid.as_ref()).cloned());
    Some(Clock {
        unresolved: tzid.is_some() && zone.is_none(),
        zone,
        zones: zones.to_vec(),
        utc: text.contains(['T', 't']) && text.ends_with(['Z', 'z']),
        date: !text.contains(['T', 't']),
    })
}

/// The cut Occurrence's identity: `at` is its text, told on the Series'
/// clock. A value written with a `Z` is placed and re-told; on a UTC or
/// floating Series the written value already is the identity.
fn cut_identity(at: &str, clock: &Clock) -> Option<IcalRecurDateTime> {
    let utc_written = at.ends_with(['Z', 'z']);
    let base = IcalRecurDateTime::parse(at.trim_end_matches(['Z', 'z']).trim()).ok()?;
    if !utc_written {
        return Some(base);
    }
    match &clock.zone {
        Some(zone) => Some(zone.local(base.seconds())),
        None if clock.unresolved => None,
        None => Some(base),
    }
}

/// The identity a date or date-time text names, on the Series' clock: a
/// value written on that clock is read as is; one written with a `Z`, or
/// under its own TZID, is placed and re-told through the same zones
/// expansion uses. A TZID no zone defines is unreadable here.
fn identity_of(text: &str, tzid: Option<&str>, clock: &Clock) -> Option<IcalRecurDateTime> {
    let utc_written = text.ends_with(['Z', 'z']);
    let base = IcalRecurDateTime::parse(text.trim_end_matches(['Z', 'z']).trim()).ok()?;
    let instant = if utc_written {
        base.seconds()
    } else if let Some(name) = tzid {
        // A TZID nothing defines cannot be told on the Series' clock:
        // unreadable, never read as floating.
        let zone = clock.zones.iter().find(|zone| zone.id == name)?;
        zone.resolve(base).literal_instant(base)
    } else {
        return Some(base);
    };
    Some(match &clock.zone {
        Some(series) => series.local(instant),
        // A floating or UTC Series reads its identities as if on UTC, as
        // the crate does.
        None => IcalRecurDateTime::from_seconds(instant),
    })
}

/// The instant a property line names, resolved on its own written form:
/// UTC for a `Z` value, its own TZID's zone for a zoned one, the civil
/// reading itself for floating and date values.
fn instant_of(line: &IcalLine<'_>, clock: &Clock) -> Option<i64> {
    let text = line.raw_value_str();
    let base = IcalRecurDateTime::parse(text.trim_end_matches(['Z', 'z']).trim()).ok()?;
    instant_of_civil(base, line, clock)
}

/// The instant a civil reading names when told on `like`'s clock.
fn instant_of_civil(civil: IcalRecurDateTime, like: &IcalLine<'_>, clock: &Clock) -> Option<i64> {
    let text = like.raw_value_str();
    if text.ends_with(['Z', 'z']) || !text.contains(['T', 't']) {
        return Some(civil.seconds());
    }
    match like.param::<TZID>() {
        Some(tzid) => clock
            .zones
            .iter()
            .find(|zone| zone.id == tzid.as_ref())
            .map(|zone| zone.resolve(civil).literal_instant(civil)),
        None => Some(civil.seconds()),
    }
}

/// Formats an instant in a property line's own written form, so a moved
/// DTEND keeps the parameters and shape it was written with. The flag
/// reports a TZID that must go: when the instant lands in the second
/// pass of a repeated fall-back hour, its local spelling resolves back
/// to the first pass (RFC 5545 reading), an hour early — so the end is
/// written in UTC instead, which denotes the instant itself.
fn format_instant(instant: i64, like: &IcalLine<'_>, clock: &Clock) -> Option<(String, bool)> {
    let text = like.raw_value_str();
    let civil = |at: IcalRecurDateTime| {
        format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}",
            at.year, at.month, at.day, at.hour, at.minute, at.second
        )
    };
    if !text.contains(['T', 't']) {
        let at = IcalRecurDateTime::from_seconds(instant);
        return Some((format!("{:04}{:02}{:02}", at.year, at.month, at.day), false));
    }
    if text.ends_with(['Z', 'z']) {
        return Some((
            format!("{}Z", civil(IcalRecurDateTime::from_seconds(instant))),
            false,
        ));
    }
    match like.param::<TZID>() {
        Some(tzid) => clock
            .zones
            .iter()
            .find(|zone| zone.id == tzid.as_ref())
            .map(|zone| {
                let local = zone.local(instant);
                if zone.resolve(local).literal_instant(local) == instant {
                    (civil(local), false)
                } else {
                    (
                        format!("{}Z", civil(IcalRecurDateTime::from_seconds(instant))),
                        true,
                    )
                }
            }),
        None => Some((civil(IcalRecurDateTime::from_seconds(instant)), false)),
    }
}

/// An identity as the Series' DTSTART would write it.
fn identity_text(at: IcalRecurDateTime, clock: &Clock) -> String {
    if clock.date {
        return format!("{:04}{:02}{:02}", at.year, at.month, at.day);
    }
    let z = if clock.utc { "Z" } else { "" };
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}{z}",
        at.year, at.month, at.day, at.hour, at.minute, at.second
    )
}

/// The UNTIL value that ends a Series at `bound`, in the form its DTSTART
/// speaks: UTC for a zoned or UTC Series (RFC 5545 3.3.10), a date for an
/// All-day one, the clock itself for a floating one.
fn until_text(bound: IcalRecurDateTime, clock: &Clock) -> Option<String> {
    if clock.date {
        return Some(format!(
            "{:04}{:02}{:02}",
            bound.year, bound.month, bound.day
        ));
    }
    match &clock.zone {
        Some(zone) => {
            let utc = IcalRecurDateTime::from_seconds(zone.resolve(bound).literal_instant(bound));
            Some(format!(
                "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
                utc.year, utc.month, utc.day, utc.hour, utc.minute, utc.second
            ))
        }
        None => Some(identity_text(bound, clock)),
    }
}

/// ISO weekdays (1 = Monday) as `BYDAY` spells them.
const WEEKDAY_CODES: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

/// The ISO weekday of a date, 1 = Monday to 7 = Sunday.
fn iso_weekday(at: IcalRecurDateTime) -> u8 {
    let days = IcalRecurDateTime {
        hour: 0,
        minute: 0,
        second: 0,
        ..at
    }
    .seconds()
    .div_euclid(DAY_SECONDS);
    ((days + 3).rem_euclid(7) + 1) as u8
}

/// The `RRULE` parts of a simple rule, on `start`'s clock: the end is
/// `start`'s wall time on the chosen last day, so the day is inclusive.
fn written_rule(
    rule: &Recurrence,
    start: IcalRecurDateTime,
    clock: &Clock,
) -> Result<Vec<String>, EditError> {
    let mut parts = vec![format!("FREQ={}", rule.freq.as_ical())];
    if rule.interval > 1 {
        parts.push(format!("INTERVAL={}", rule.interval));
    }
    if rule.freq == RecurrenceFrequency::Weekly {
        let mut days = rule
            .weekdays
            .clone()
            .unwrap_or_else(|| vec![iso_weekday(start)]);
        days.sort_unstable();
        days.dedup();
        let codes: Vec<&str> = days
            .iter()
            .filter_map(|day| {
                WEEKDAY_CODES
                    .get(usize::from(*day).checked_sub(1)?)
                    .copied()
            })
            .collect();
        if !codes.is_empty() {
            parts.push(format!("BYDAY={}", codes.join(",")));
        }
    }
    match &rule.end {
        RecurrenceEnd::Never => {}
        RecurrenceEnd::Count { count } => parts.push(format!("COUNT={count}")),
        RecurrenceEnd::Until { date } => {
            let date = date.parse::<Date>().map_err(|_| EditError::BadRecurrence)?;
            let mut bound = start;
            bound.year = date.year() as i32;
            bound.month = date.month() as u8;
            bound.day = date.day() as u8;
            if bound < start {
                return Err(EditError::RecurrenceBeforeStart);
            }
            let until = until_text(bound, clock).ok_or(EditError::BadRecurrence)?;
            parts.push(format!("UNTIL={until}"));
        }
    }
    Ok(parts)
}

/// Whether a raw rule's UNTIL is written in UTC (a `Z` value), which a
/// zoned Series converts back to its own clock for display.
fn until_is_utc(raw: &str) -> bool {
    raw.split(';').any(|part| {
        part.split_once('=').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("UNTIL") && value.trim().ends_with(['Z', 'z'])
        })
    })
}

/// An UNTIL as the day it ends on, read on the Series' clock: a UTC bound
/// of a zoned Series is placed in its zone first.
fn until_date(until: IcalRecurDateTime, clock: &Clock, utc: bool) -> String {
    let shown = if utc && !clock.date {
        match &clock.zone {
            Some(zone) => zone.local(until.seconds()),
            None => until,
        }
    } else {
        until
    };
    format!("{:04}-{:02}-{:02}", shown.year, shown.month, shown.day)
}

/// Whether the imported UNTIL names the cutoff the date editor would write
/// for `start` on its shown date: when it does not, re-saving would add or
/// drop the last Occurrence.
fn until_round_trips(
    until: IcalRecurDateTime,
    start: IcalRecurDateTime,
    clock: &Clock,
    until_utc: bool,
) -> bool {
    let date = until_date(until, clock, until_utc);
    let Ok(shown) = date.parse::<Date>() else {
        return false;
    };
    let mut bound = start;
    bound.year = shown.year() as i32;
    bound.month = shown.month() as u8;
    bound.day = shown.day() as u8;
    if clock.date {
        return (until.year, until.month, until.day) == (bound.year, bound.month, bound.day);
    }
    let instant = |at: IcalRecurDateTime| match &clock.zone {
        Some(zone) => zone.resolve(at).literal_instant(at),
        None => at.seconds(),
    };
    let imported = if until_utc {
        // A `Z` value is UTC already, whatever DTSTART's zone.
        until.seconds()
    } else {
        instant(until)
    };
    instant(bound) == imported
}

/// The cutoff's clock time as a reader sees it: local for a UTC value on a
/// zoned Series, as written otherwise.
fn until_time(until: IcalRecurDateTime, clock: &Clock, until_utc: bool) -> String {
    let (hour, minute, second) = match (&clock.zone, until_utc, clock.date) {
        (Some(zone), true, false) => {
            let local = zone.local(until.seconds());
            (local.hour, local.minute, local.second)
        }
        _ => (until.hour, until.minute, until.second),
    };
    if second == 0 {
        format!("{hour:02}:{minute:02}")
    } else {
        format!("{hour:02}:{minute:02}:{second:02}")
    }
}

/// `YYYY-MM-DD` as a summary reads it: `31 Mar 2027`.
fn pretty_date(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = iso.split('-');
    let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return iso.to_owned();
    };
    let month = month
        .parse::<usize>()
        .ok()
        .and_then(|month| MONTHS.get(month.checked_sub(1)?).copied())
        .unwrap_or("");
    let day = day.trim_start_matches('0');
    format!("{day} {month} {year}")
}

/// A rule as one readable sentence.
fn describe_rule(
    rule: &IcalRecurRule,
    start: Option<IcalRecurDateTime>,
    clock: Option<&Clock>,
    until_utc: bool,
) -> String {
    let mut text = describe_frequency(rule);
    if !rule.by_day.is_empty() {
        let days: Vec<String> = rule
            .by_day
            .iter()
            .map(|day| {
                let name = weekday_name(day.weekday);
                match day.ordinal {
                    None => name[..3].to_owned(),
                    Some(-1) => format!("the last {name}"),
                    Some(ordinal) => format!("the {}{} {name}", ordinal, ordinal_suffix(ordinal)),
                }
            })
            .collect();
        text.push_str(&format!(" on {}", days.join(", ")));
    }
    if !rule.by_month_day.is_empty() {
        let days: Vec<String> = rule
            .by_month_day
            .iter()
            .map(|day| match day {
                -1 => "the last day".to_owned(),
                day if *day < 0 => format!("{} days from the end", -day),
                day => format!("day {day}"),
            })
            .collect();
        text.push_str(&format!(" on {}", days.join(", ")));
    }
    if !rule.by_month.is_empty() {
        text.push_str(&format!(" in {}", describe_months(rule)));
    }
    text.push_str(&describe_qualifiers(rule));
    if let Some(count) = rule.count {
        text.push_str(&format!(", {count} times"));
    }
    if let Some(until) = rule.until {
        text.push_str(&describe_until(until, start, clock, until_utc));
    }
    text
}

/// How often a rule repeats: `Weekly`, `Every 2 weeks`.
fn describe_frequency(rule: &IcalRecurRule) -> String {
    let (unit, single) = match rule.freq {
        IcalRecurFreq::Secondly => ("second", "Every second"),
        IcalRecurFreq::Minutely => ("minute", "Every minute"),
        IcalRecurFreq::Hourly => ("hour", "Every hour"),
        IcalRecurFreq::Daily => ("day", "Daily"),
        IcalRecurFreq::Weekly => ("week", "Weekly"),
        IcalRecurFreq::Monthly => ("month", "Monthly"),
        IcalRecurFreq::Yearly => ("year", "Yearly"),
    };
    match rule.interval {
        0 | 1 => single.into(),
        interval => format!("Every {interval} {unit}s"),
    }
}

/// The months a rule names.
fn describe_months(rule: &IcalRecurRule) -> String {
    const MONTHS: [&str; 12] = [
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
    rule.by_month
        .iter()
        .map(|month| {
            let name = MONTHS
                .get(usize::from(month.number).saturating_sub(1) % 12)
                .copied()
                .unwrap_or("a month");
            if month.leap {
                format!("{name} (leap)")
            } else {
                name.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What a rule says besides its days, months and end, so a rule the editor
/// cannot represent is still fully readable: nothing is silently dropped.
fn describe_qualifiers(rule: &IcalRecurRule) -> String {
    fn numbers<T: ToString>(what: &str, values: &[T]) -> Option<String> {
        let values: Vec<String> = values.iter().map(ToString::to_string).collect();
        (!values.is_empty()).then(|| format!(", {what} {}", values.join(", ")))
    }
    let mut text: String = [
        numbers("hours", &rule.by_hour),
        numbers("minutes", &rule.by_minute),
        numbers("seconds", &rule.by_second),
        numbers("days of the year", &rule.by_year_day),
        numbers("weeks", &rule.by_week_no),
        numbers("position", &rule.by_set_pos),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(scale) = &rule.scale {
        text.push_str(&format!(", on the {scale} calendar"));
    }
    if rule.week_start != IcalRecurWeekday::Monday {
        text.push_str(&format!(", weeks start {}", weekday_name(rule.week_start)));
    }
    text.push_str(match rule.skip {
        IcalRecurSkip::Omit => "",
        IcalRecurSkip::Backward => ", moving an invalid date back",
        IcalRecurSkip::Forward => ", moving an invalid date forward",
    });
    text
}

/// The date a rule repeats until.
fn describe_until(
    until: IcalRecurDateTime,
    start: Option<IcalRecurDateTime>,
    clock: Option<&Clock>,
    until_utc: bool,
) -> String {
    let date = match clock {
        Some(clock) => until_date(until, clock, until_utc),
        None => format!("{:04}-{:02}-{:02}", until.year, until.month, until.day),
    };
    let mut text = format!(", until {}", pretty_date(&date));
    // The date alone hides the cutoff time: show it when moving the
    // bound to DTSTART's wall time would change which Occurrences count.
    if let (Some(clock), Some(start)) = (clock, start)
        && !clock.date
        && !until_round_trips(until, start, clock, until_utc)
    {
        text.push_str(&format!(" at {}", until_time(until, clock, until_utc)));
    }
    text
}

/// `1st`, `2nd`, `3rd`, `4th`, …
fn ordinal_suffix(ordinal: i16) -> &'static str {
    match ordinal.unsigned_abs() % 100 {
        11..=13 => "th",
        _ => match ordinal.unsigned_abs() % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        },
    }
}

/// A crate weekday's full English name.
fn weekday_name(weekday: IcalRecurWeekday) -> &'static str {
    const NAMES: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    NAMES[usize::from(iso_of(weekday)).saturating_sub(1) % 7]
}

/// How an Event without a rule repeats, in words.
const NO_REPEAT: &str = "Does not repeat";

/// How a Series of single dates repeats, in words.
const NO_RULE: &str = "No repeat rule";

/// A rule nothing here can word.
fn custom_repeat(raw: &str) -> String {
    format!("Custom repeat ({raw})")
}

/// The crate weekday of an ISO number, the inverse of [`iso_of`].
fn weekday_of_iso(iso: u8) -> IcalRecurWeekday {
    match iso {
        1 => IcalRecurWeekday::Monday,
        2 => IcalRecurWeekday::Tuesday,
        3 => IcalRecurWeekday::Wednesday,
        4 => IcalRecurWeekday::Thursday,
        5 => IcalRecurWeekday::Friday,
        6 => IcalRecurWeekday::Saturday,
        _ => IcalRecurWeekday::Sunday,
    }
}

/// The ISO number of a crate weekday, 1 = Monday to 7 = Sunday.
fn iso_of(weekday: IcalRecurWeekday) -> u8 {
    match weekday {
        IcalRecurWeekday::Monday => 1,
        IcalRecurWeekday::Tuesday => 2,
        IcalRecurWeekday::Wednesday => 3,
        IcalRecurWeekday::Thursday => 4,
        IcalRecurWeekday::Friday => 5,
        IcalRecurWeekday::Saturday => 6,
        IcalRecurWeekday::Sunday => 7,
    }
}

/// The simple rule a parsed `RRULE` spells, when the editor can represent
/// it exactly: the four frequencies, an interval, plain weekly weekdays and
/// one end.
fn editable_rule(
    rule: &IcalRecurRule,
    start: IcalRecurDateTime,
    clock: &Clock,
    until_utc: bool,
) -> Option<Recurrence> {
    let freq = match rule.freq {
        IcalRecurFreq::Daily => RecurrenceFrequency::Daily,
        IcalRecurFreq::Weekly => RecurrenceFrequency::Weekly,
        IcalRecurFreq::Monthly => RecurrenceFrequency::Monthly,
        IcalRecurFreq::Yearly => RecurrenceFrequency::Yearly,
        _ => return None,
    };
    if !(1..=99).contains(&rule.interval)
        || rule.count.is_some_and(|count| !(1..=999).contains(&count))
        || rule.week_start != IcalRecurWeekday::Monday
        || rule.scale.is_some()
        || rule.skip != IcalRecurSkip::Omit
        || !rule.by_second.is_empty()
        || !rule.by_minute.is_empty()
        || !rule.by_hour.is_empty()
        || !rule.by_month_day.is_empty()
        || !rule.by_year_day.is_empty()
        || !rule.by_week_no.is_empty()
        || !rule.by_month.is_empty()
        || !rule.by_set_pos.is_empty()
    {
        return None;
    }
    let weekdays = if rule.by_day.is_empty() {
        None
    } else {
        if freq != RecurrenceFrequency::Weekly {
            return None;
        }
        let mut days = Vec::new();
        for day in &rule.by_day {
            if day.ordinal.is_some() {
                return None;
            }
            days.push(iso_of(day.weekday));
        }
        days.sort_unstable();
        days.dedup();
        Some(days)
    };
    let end = match (rule.count, rule.until) {
        // The editor writes one end only: a rule carrying both stays custom,
        // so a save cannot silently drop one of its bounds.
        (Some(_), Some(_)) => return None,
        (Some(count), _) => RecurrenceEnd::Count { count },
        (None, Some(until)) => {
            let date = until_date(until, clock, until_utc);
            // The date editor writes DTSTART's wall time on the chosen day.
            // An imported cutoff anywhere else would move when the rule is
            // re-saved (adding or dropping the last Occurrence), so such a
            // rule stays custom rather than round-tripping wrongly.
            if !until_round_trips(until, start, clock, until_utc) {
                return None;
            }
            RecurrenceEnd::Until { date }
        }
        (None, None) => RecurrenceEnd::Never,
    };
    Some(Recurrence {
        freq,
        interval: rule.interval,
        weekdays,
        end,
    })
}

/// How many instances the Series' rules generate before `cut`, exclusions
/// and additions aside: the count a recount subtracts from COUNT.
fn rule_walk(
    set: &ical::recur::set::IcalRecurSet,
    cut: IcalRecurDateTime,
    zone: Option<&IcalTz>,
) -> (u32, Option<IcalRecurDateTime>, Option<IcalRecurDateTime>) {
    let Some(start) = set.start else {
        return (0, None, None);
    };
    let mut before = 0;
    let mut next: Option<IcalRecurDateTime> = None;
    let mut last = None;
    for rule in &set.rules {
        let expand = ical::recur::expand::IcalRecurExpand::new(rule.clone(), start);
        // Zone-aware, like the timeline: a nonexistent local time in a
        // DST gap is skipped without spending a COUNT slot, while an
        // EXDATE'd instance still spends one. Counting the raw civil
        // stream recounts the tail one occurrence short.
        let expand = match zone {
            Some(zone) => expand.in_zone(zone.clone()),
            None => expand,
        };
        for identity in expand {
            if identity < cut {
                before += 1;
                last = Some(identity);
            } else {
                next = Some(match next {
                    Some(current) if current <= identity => current,
                    _ => identity,
                });
                break;
            }
        }
    }
    (before, next, last)
}

/// Ends the Primary's rule at `until`, changing only the parts the bound
/// touches: every other rule part stays byte for byte, and a COUNT —
/// exclusive with UNTIL — is dropped.
fn bound_rule(component: &mut IcalCst<'_>, until: &str) {
    let Some(line) = rrule_line_mut(component) else {
        return;
    };
    let bound = format!("UNTIL={until}");
    let mut parts = rule_parts(line);
    parts.retain(|part| !part_is(part, "COUNT"));
    match parts.iter_mut().find(|part| part_is(part, "UNTIL")) {
        Some(found) => *found = bound,
        None => parts.push(bound),
    }
    set_rule_value(line, &parts);
}

/// Recounts a COUNT that included the `before` Occurrences that stayed
/// behind, so the new Series ends where the old one would have. A rule
/// bounded by UNTIL, or open-ended, keeps its end as it is.
fn recount_rule(component: &mut IcalCst<'_>, before: u32) {
    let Some(line) = rrule_line_mut(component) else {
        return;
    };
    let mut parts = rule_parts(line);
    let Some(count) = parts.iter().position(|part| part_is(part, "COUNT")) else {
        return;
    };
    let kept = parts[count]
        .split_once('=')
        .and_then(|(_, value)| value.trim().parse::<u32>().ok())
        .map(|count| count.saturating_sub(before))
        .unwrap_or(1)
        .max(1);
    parts[count] = format!("COUNT={kept}");
    set_rule_value(line, &parts);
}

/// The Primary's RRULE line, mutable: the one line both rule surgeries
/// rewrite.
fn rrule_line_mut<'c, 'i>(component: &'c mut IcalCst<'i>) -> Option<&'c mut IcalLine<'i>> {
    component.items.iter_mut().find_map(|item| match item {
        IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case("RRULE") => Some(line),
        _ => None,
    })
}

/// A rule value's `;`-separated parts, as owned text.
fn rule_parts(line: &IcalLine<'_>) -> Vec<String> {
    line.raw_value_str().split(';').map(str::to_owned).collect()
}

/// Whether a rule's part is the one called `name`.
fn part_is(part: &str, name: &str) -> bool {
    part.split_once('=')
        .is_some_and(|(found, _)| found.trim().eq_ignore_ascii_case(name))
}

/// Lets every rule of a component go on forever.
fn drop_rule_end(component: &mut IcalCst<'_>) {
    for item in &mut component.items {
        let IcalItem::Prop(line) = item else { continue };
        if !line.name.get().eq_ignore_ascii_case("RRULE") {
            continue;
        }
        let mut parts = rule_parts(line);
        parts.retain(|part| !part_is(part, "UNTIL") && !part_is(part, "COUNT"));
        if !parts.is_empty() {
            set_rule_value(line, &parts);
        }
    }
}

/// Writes a rule's value back as its `;`-separated parts, each part its own
/// component of `,`-separated values, so no separator is escaped into the
/// text. The first part replaces the whole value; the rest replace their
/// components one by one.
fn set_rule_value(line: &mut IcalLine<'_>, parts: &[String]) {
    let mut values: Vec<String> = parts[0].split(',').map(str::to_owned).collect();
    line.value.set(&values);
    for (i, part) in parts.iter().enumerate().skip(1) {
        values = part.split(',').map(str::to_owned).collect();
        line.value.set_component(i, &values);
    }
}

/// Gives every VEVENT in the resource the same new UID, the one a Split
/// renames its Series to: a resource holds one Event (RFC 4791 4.1).
fn set_uids(root: &mut IcalCst<'_>, uid: &str) {
    for item in &mut root.items {
        let IcalItem::Component(child) = item else {
            continue;
        };
        if is_vevent(child) {
            set_prop(child, "UID", uid);
        }
    }
}

/// Drops the Override VEVENTs `keep` does not keep, by the identity each
/// one's RECURRENCE-ID names. An Override whose identity cannot be read is
/// kept: dropping bytes over a failed read would be silent data loss.
fn drop_overrides(root: &mut IcalCst<'_>, clock: &Clock, keep: impl Fn(IcalRecurDateTime) -> bool) {
    root.items.retain(|item| match item {
        IcalItem::Component(child) if is_vevent(child) => match prop_line(child, "RECURRENCE-ID") {
            Some(line) => {
                let tzid = line.param::<TZID>();
                identity_of(&line.raw_value_str(), tzid.as_deref(), clock).is_none_or(&keep)
            }
            None => true,
        },
        _ => true,
    });
}

/// Drops the `name` date-list values (EXDATE, RDATE) `keep` does not
/// keep, whole lines when nothing in them stays: a Split partitions
/// both by the cut, since UNTIL ends only the rule, never an RDATE.
/// The values keep their own spelling and parameters.
fn filter_datelist(
    component: &mut IcalCst<'_>,
    name: &str,
    clock: &Clock,
    keep: impl Fn(IcalRecurDateTime) -> bool,
) {
    let mut drop: Vec<usize> = Vec::new();
    for (index, item) in component.items.iter_mut().enumerate() {
        let IcalItem::Prop(line) = item else { continue };
        if !line.name.get().eq_ignore_ascii_case(name) {
            continue;
        }
        let tzid = line.param::<TZID>();
        let tzid = tzid.as_deref();
        let kept: Vec<String> = line
            .value
            .decode_list()
            .iter()
            .filter(|value| {
                // An RDATE period names its start: `start/end`.
                let named = value.split('/').next().unwrap_or(value);
                identity_of(named, tzid, clock).is_none_or(&keep)
            })
            .map(|value| value.to_string())
            .collect();
        if kept.is_empty() {
            drop.push(index);
        } else {
            line.value.set(&kept);
        }
    }
    for index in drop.iter().rev() {
        component.items.remove(*index);
    }
}

/// Whether a property name belongs to a recurrence set: the rule, extra
/// dates, or exclusions.
fn is_recurrence_prop(name: &str) -> bool {
    name.eq_ignore_ascii_case("RRULE")
        || name.eq_ignore_ascii_case("RDATE")
        || name.eq_ignore_ascii_case("EXDATE")
}

/// Whether a Primary is a Series at all: a recurrence rule, or RDATEs
/// alone (a tail an earlier Split left rule-less can be split again).
fn is_series(component: &IcalCst<'_>) -> bool {
    prop_line(component, "RRULE").is_some() || prop_line(component, "RDATE").is_some()
}

/// The UTC instant an RRULE's `UNTIL` names: `Ok(None)` when the rule has
/// none, `Err` when it carries one that is not a plain UTC date-time (a
/// DATE or a local value). Only a certain bound may cut a Series short.
fn rrule_until(rule: &str) -> Result<Option<Timestamp>, ()> {
    let mut until = None;
    for part in rule.split(';') {
        let Some((name, value)) = part.split_once('=') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("UNTIL") {
            continue;
        }
        let value = value.trim();
        let Some(stamp) = value.strip_suffix(['Z', 'z']) else {
            return Err(());
        };
        // ASCII first: the slices below are byte offsets, and a multi-byte
        // character straddling one would panic instead of widening the span.
        if !stamp.is_ascii() || stamp.len() != 15 || stamp.as_bytes().get(8) != Some(&b'T') {
            return Err(());
        }
        let read = format!(
            "{}-{}-{}T{}:{}:{}Z",
            &stamp[0..4],
            &stamp[4..6],
            &stamp[6..8],
            &stamp[9..11],
            &stamp[11..13],
            &stamp[13..15]
        )
        .parse::<Timestamp>();
        let Ok(at) = read else {
            return Err(());
        };
        until = Some(until.map_or(at, |seen: Timestamp| seen.max(at)));
    }
    Ok(until)
}

/// The first video meeting link in a text, which may be HTML. Any server
/// named `meet.` counts: self-hosted Jitsi commonly is.
fn meeting_link(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    lower.match_indices("https://").find_map(|(start, _)| {
        let link = text[start..]
            .split(|ch: char| ch.is_whitespace() || matches!(ch, '<' | '>' | '"'))
            .next()?
            .trim_end_matches([')', ']', '.', ',', ';', '\'']);
        let lower = &lower[start..start + link.len()];
        [
            "jitsi",
            "meet.jit.si",
            "https://meet.",
            "teams.microsoft.com",
            "teams.live.com",
        ]
        .iter()
        .any(|service| lower.contains(service))
        .then(|| link.to_owned())
    })
}

/// The first property line of `name` in a component.
/// An RFC 5545 TEXT value (3.3.11) with its escapes read: `\\`, `\;`,
/// `\,` and `\n` or `\N`. Any other backslash is kept as written.
fn unescape_text(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            text.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => text.push('\n'),
            Some(escaped @ ('\\' | ';' | ',')) => text.push(escaped),
            Some(other) => {
                text.push('\\');
                text.push(other);
            }
            None => text.push('\\'),
        }
    }
    text
}

fn prop_line<'c, 'i>(component: &'c IcalCst<'i>, name: &str) -> Option<&'c IcalLine<'i>> {
    component.items.iter().find_map(|item| match item {
        IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case(name) => Some(line),
        _ => None,
    })
}

/// An [`Edit::Update`]'s new end: a DTEND text (and whether its TZID
/// goes), or a DURATION.
enum End {
    At(String, bool),
    Lasting(String),
}

/// Sets a component's SUMMARY, adding the line when it has none.
fn set_summary(component: &mut IcalCst<'_>, summary: &str) {
    if component.prop::<SUMMARY>().is_none() {
        component.push_line(IcalLine::text("SUMMARY", ""));
    }
    component
        .prop_mut::<SUMMARY>()
        .expect("a SUMMARY, found or just added")
        .set_text(summary);
}

/// Gives a component a DTEND at `end`, written like its DTSTART, in place
/// of its DURATION.
fn replace_duration(component: &mut IcalCst<'_>, end: i64, clock: &Clock) -> Result<(), EditError> {
    remove_prop(component, "DURATION");
    let mut line = prop_line(component, "DTSTART")
        .ok_or(EditError::NotTimed)?
        .clone();
    line.name.set("DTEND");
    let (text, drop_zone) = format_instant(end, &line, clock).ok_or(EditError::NotTimed)?;
    line.value.set(&[text]);
    if drop_zone {
        line.params
            .retain(|param| !param.name.get().eq_ignore_ascii_case("TZID"));
    }
    component.push_line(line);
    Ok(())
}

/// Sets a component's LOCATION, adding the line when it has none and
/// removing it when `location` is empty.
fn set_location(component: &mut IcalCst<'_>, location: &str) {
    if location.is_empty() {
        remove_prop(component, "LOCATION");
        return;
    }
    if component.prop::<LOCATION>().is_none() {
        component.push_line(IcalLine::text("LOCATION", ""));
    }
    component
        .prop_mut::<LOCATION>()
        .expect("a LOCATION, found or just added")
        .set_text(location);
}

/// Sets a component's DESCRIPTION, adding the line when it has none. An
/// empty text keeps an empty line.
fn set_description(component: &mut IcalCst<'_>, description: &str) {
    if component.prop::<DESCRIPTION>().is_none() {
        component.push_line(IcalLine::text("DESCRIPTION", ""));
    }
    component
        .prop_mut::<DESCRIPTION>()
        .expect("a DESCRIPTION, found or just added")
        .set_text(description);
}

/// Writes the start and end [`times_text_on`] told.
fn set_times(component: &mut IcalCst<'_>, ((start, drop_start_zone), end): ((String, bool), End)) {
    set_prop(component, "DTSTART", &start);
    if drop_start_zone {
        drop_param(component, "DTSTART", "TZID");
    }
    match end {
        End::At(end, drop_end_zone) => {
            set_prop(component, "DTEND", &end);
            if drop_end_zone {
                drop_param(component, "DTEND", "TZID");
            }
        }
        End::Lasting(duration) => {
            remove_prop(component, "DURATION");
            component.push_line(IcalLine::text("DURATION", duration));
        }
    }
}

/// A property's value as the component writes it.
fn written_value(component: &IcalCst<'_>, name: &str) -> Option<String> {
    prop_line(component, name).map(|line| line.raw_value_str().into_owned())
}

/// The DESCRIPTION a component writes itself, as text.
fn own_description(component: &IcalCst<'_>) -> Option<String> {
    component
        .prop::<DESCRIPTION>()
        .map(|description| description.0.into_owned())
}

/// Brings a Series' changed fields to an Override that writes the Series'
/// old value itself. One that writes none inherits the new value through
/// the read rule, and one with another value keeps its own choice.
fn follow_fields(component: &mut IcalCst<'_>, changes: &Changes, was: &BeforeEdit) {
    let repeats = |component: &IcalCst<'_>, name: &str, old: &Option<String>| {
        old.is_some() && written_value(component, name) == *old
    };
    // CLASS and TRANSP are names: case and space around them say nothing.
    let repeats_name = |component: &IcalCst<'_>, name: &str, old: &Option<String>| {
        old.as_ref()
            .zip(written_value(component, name))
            .is_some_and(|(old, own)| own.trim().eq_ignore_ascii_case(old.trim()))
    };
    if let Some(summary) = &changes.summary
        && repeats(component, "SUMMARY", &was.summary)
    {
        set_summary(component, summary);
    }
    if let Some(location) = &changes.location
        && repeats(component, "LOCATION", &was.location)
    {
        set_location(component, location);
    }
    if let Some(description) = &changes.description {
        follow_description(component, description, was);
    }
    if let Some(categories) = &changes.categories
        && prop_line(component, "CATEGORIES").is_some()
        && same_categories(&categories_in(component), &was.categories)
    {
        set_categories(component, categories);
    }
    if let Some(class) = changes.class
        && repeats_name(component, "CLASS", &was.class)
    {
        set_class(component, class);
    }
    if let Some(transparency) = changes.transparency
        && repeats_name(component, "TRANSP", &was.transparency)
    {
        set_transparency(component, transparency);
    }
}

/// [`follow_fields`] for the DESCRIPTION, compared as text.
fn follow_description(component: &mut IcalCst<'_>, description: &str, was: &BeforeEdit) {
    let own = own_description(component);
    if own.is_none() || own != was.description {
        return;
    }
    if description.is_empty() {
        remove_prop(component, "DESCRIPTION");
    } else {
        set_description(component, description);
    }
}

/// Moves a Series' rules, RDATEs and EXDATEs with its start.
fn shift_recurrence(primary: &mut IcalCst<'static>, shift: &SeriesShift) -> Result<(), EditError> {
    let mut drop_lines: Vec<usize> = Vec::new();
    let mut pushed_lines: Vec<IcalLine> = Vec::new();
    for (index, item) in primary.items.iter_mut().enumerate() {
        let IcalItem::Prop(line) = item else {
            continue;
        };
        if !is_recurrence_prop(line.name.get()) {
            continue;
        }
        if line.name.get().eq_ignore_ascii_case("RRULE") {
            shift_rule_weekdays(line, shift.days)?;
            shift_rule_until(line, shift)?;
            continue;
        }
        let (kept, moved) = shift_datelist(line, shift)?;
        if moved.is_empty() {
            line.value.set(&kept);
            continue;
        }
        // Values that must drop their TZID (their shifted instant only
        // reads in UTC) move to a sibling line of the same name without
        // it, instead of de-zoning the values that still read in the
        // line's zone.
        let mut sibling = line.clone();
        sibling
            .params
            .retain(|param| !param.name.get().eq_ignore_ascii_case("TZID"));
        sibling.value.set(&moved);
        pushed_lines.push(sibling);
        if kept.is_empty() {
            drop_lines.push(index);
        } else {
            line.value.set(&kept);
        }
    }
    let mut index = 0usize;
    primary.items.retain(|_| {
        let keep = !drop_lines.contains(&index);
        index += 1;
        keep
    });
    for line in pushed_lines {
        primary.push_line(line);
    }
    Ok(())
}

/// Shifts every value of an RDATE or EXDATE line: first the ones that stay
/// on the line, then the ones only UTC can say.
fn shift_datelist(
    line: &IcalLine<'_>,
    shift: &SeriesShift,
) -> Result<(Vec<String>, Vec<String>), EditError> {
    let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
    let (mut kept, mut moved) = (Vec::new(), Vec::new());
    for value in line.raw_value_str().split(',') {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let (text, drop) = shift_datelist_value(
            value,
            tzid.as_deref(),
            line,
            &shift.clock,
            shift.civil_start_delta,
        )?;
        if drop {
            moved.push(text);
        } else {
            kept.push(text);
        }
    }
    Ok((kept, moved))
}

/// Where the value of a rule's `part` (`"UNTIL="`) stands in its text.
fn rule_part(rule: &str, part: &str) -> Option<Range<usize>> {
    let start = rule.to_ascii_uppercase().find(part)? + part.len();
    let end = rule[start..]
        .find(';')
        .map_or(rule.len(), |offset| start + offset);
    Some(start..end)
}

/// Writes `value` over the `at` range of a rule's text.
fn replace_rule_part(line: &mut IcalLine<'_>, rule: &str, at: Range<usize>, value: &str) {
    let replaced = format!("{}{value}{}", &rule[..at.start], &rule[at.end..]);
    let parts: Vec<String> = replaced.split(';').map(str::to_owned).collect();
    set_rule_value(line, &parts);
}

/// A day-moving shift must carry weekday selectors with it (DTSTART moved
/// weekdays too), or the rule and the shifted identities describe different
/// schedules. Ordinal selectors (1MO) cannot be translated safely.
fn shift_rule_weekdays(line: &mut IcalLine<'_>, days: i64) -> Result<(), EditError> {
    const WEEKDAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
    let rule = line.raw_value_str().into_owned();
    let Some(at) = rule_part(&rule, "BYDAY=").filter(|_| days != 0) else {
        return Ok(());
    };
    let translated = rule[at.clone()]
        .split(',')
        .map(|code| {
            let index = WEEKDAYS.iter().position(|day| *day == code.trim())?;
            Some(WEEKDAYS[(index as i64 + days).rem_euclid(7) as usize])
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(EditError::UnsupportedRuleShift)?;
    replace_rule_part(line, &rule, at, &translated.join(","));
    Ok(())
}

/// Moves a rule's UNTIL with its Series, in the form it was written.
///
/// The rule generates its Occurrences by civil time and the move shifts
/// their identities by the civil delta, as [`shift_datelist_value`] does:
/// the end takes the same shift. An elapsed shift differs by an hour
/// whenever the old and the new start are on different sides of a clock
/// change, and an end moved that way drops the last Occurrence.
fn shift_rule_until(line: &mut IcalLine<'_>, shift: &SeriesShift) -> Result<(), EditError> {
    let clock = &shift.clock;
    let rule = line.raw_value_str().into_owned();
    let Some(at) = rule_part(&rule, "UNTIL=") else {
        return Ok(());
    };
    let token = rule[at.clone()].trim();
    if shift.civil_start_delta == 0 {
        // Nothing moves: leave the end as written, so a bound in the
        // second pass of a repeated DST hour is not written back at the
        // first one.
        return Ok(());
    }
    let identity = identity_of(token, None, clock).ok_or(EditError::NotTimed)?;
    let shifted = IcalRecurDateTime::from_seconds(identity.seconds() + shift.civil_start_delta);
    let mut text = if token.ends_with(['Z', 'z']) {
        // The bound was read at the instant it names, so one in the second
        // pass of a repeated DST hour keeps that pass's clock time. It is
        // written back in UTC (as RFC 5545 requires against a zoned
        // DTSTART), whatever the Series' own clock writes.
        let utc = IcalRecurDateTime::from_seconds(series_instant(shifted, clock));
        format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
            utc.year, utc.month, utc.day, utc.hour, utc.minute, utc.second
        )
    } else {
        identity_text(shifted, clock)
    };
    if !token.contains(['T', 't']) {
        text.truncate(8);
    }
    replace_rule_part(line, &rule, at, &text);
    Ok(())
}

/// A component's CATEGORIES: every CATEGORIES line flattened, split on
/// unescaped commas, trimmed, empty items dropped and case-insensitive
/// duplicates collapsed to their first spelling, in written order.
fn categories_in(component: &IcalCst<'_>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for item in &component.items {
        let IcalItem::Prop(line) = item else { continue };
        if !line.name.get().eq_ignore_ascii_case("CATEGORIES") {
            continue;
        }
        for value in line.value.decode_list() {
            let value = value.trim();
            if value.is_empty() || found.iter().any(|seen| seen.eq_ignore_ascii_case(value)) {
                continue;
            }
            found.push(value.to_owned());
        }
    }
    found
}

/// Whether two CATEGORIES lists name the same Categories, case aside.
fn same_categories(left: &[String], right: &[String]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| left.eq_ignore_ascii_case(right))
}

/// A component's CLASS, when it writes one: the first CLASS line's value.
fn class_in(component: &IcalCst<'_>) -> Option<EventClass> {
    prop_line(component, "CLASS").map(|line| EventClass::parse(&line.raw_value_str()))
}

/// A component's TRANSP, when it writes one: the first TRANSP line's value.
fn transparency_in(component: &IcalCst<'_>) -> Option<EventTransparency> {
    prop_line(component, "TRANSP").map(|line| EventTransparency::parse(Some(&line.raw_value_str())))
}

/// Sets a component's TRANSP, adding the line when it has none. Busy is
/// written explicitly (`OPAQUE`) rather than removed, so an Override keeps
/// its own choice instead of inheriting a free Series.
fn set_transparency(component: &mut IcalCst<'_>, transparency: EventTransparency) {
    if prop_line(component, "TRANSP").is_none() {
        component.push_line(IcalLine::text("TRANSP", transparency.as_ical()));
    }
    set_prop(component, "TRANSP", transparency.as_ical());
}

/// Sets a component's CLASS, adding the line when it has none.
fn set_class(component: &mut IcalCst<'_>, class: EventClass) {
    if prop_line(component, "CLASS").is_none() {
        component.push_line(IcalLine::text("CLASS", class.as_ical()));
        return;
    }
    set_prop(component, "CLASS", class.as_ical());
}

/// Replaces a component's CATEGORIES with one canonical line, or removes
/// every line when the list is empty. Each Category is escaped as RFC 5545
/// TEXT, so a comma inside one stays part of it.
fn set_categories(component: &mut IcalCst<'_>, categories: &[String]) {
    if categories.is_empty() {
        remove_prop(component, "CATEGORIES");
        return;
    }
    let mut written = false;
    let mut extra = Vec::new();
    for (index, item) in component.items.iter_mut().enumerate() {
        let IcalItem::Prop(line) = item else { continue };
        if !line.name.get().eq_ignore_ascii_case("CATEGORIES") {
            continue;
        }
        if written {
            extra.push(index);
        } else {
            line.value.set(categories);
            written = true;
        }
    }
    for index in extra.into_iter().rev() {
        component.items.remove(index);
    }
    if !written {
        component.push_line(IcalLine::text("CATEGORIES", ""));
        if let Some(IcalItem::Prop(line)) = component
            .items
            .iter_mut()
            .rev()
            .find(|item| matches!(item, IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case("CATEGORIES")))
        {
            line.value.set(categories);
        }
    }
}

/// The instant a Series-clock civil identity names: the inverse of
/// `identity_of`'s reading onto the Series' clock. (Reading the civil
/// value back through a property line's own form would misread a
/// UTC-written identity of a zoned Series as UTC civil time.)
/// The total length of a parsed DURATION span in seconds.
fn span_total_seconds(span: &jiff::Span) -> i64 {
    (i64::from(span.get_weeks()) * 7 + i64::from(span.get_days())) * 86_400
        + i64::from(span.get_hours()) * 3_600
        + span.get_minutes() * 60
        + span.get_seconds()
}

fn series_instant(civil: IcalRecurDateTime, clock: &Clock) -> i64 {
    match &clock.zone {
        Some(zone) => zone.resolve(civil).literal_instant(civil),
        None => civil.seconds(),
    }
}

/// Shifts one EXDATE/RDATE value by `delta` seconds of real time: the
/// identity is resolved on the Series' clock to an instant, shifted,
/// and written back in the line's own form. An RDATE period's end
/// shifts with its start (span preserved); a duration end is left.
fn shift_datelist_value(
    value: &str,
    tzid: Option<&str>,
    line: &IcalLine<'_>,
    clock: &Clock,
    delta: i64,
) -> Result<(String, bool), EditError> {
    // Returns (text, instant, needs_utc_fallback).
    let shift_one = |text: &str| -> Result<(String, i64, bool), EditError> {
        // Identities live on the Series' clock and the rule generates
        // occurrences by civil time, so the shift is civil: a weekly
        // 09:00 stays 09:00-shaped across a DST transition even though
        // the elapsed gap to the next occurrence changes.
        let identity = identity_of(text, tzid, clock).ok_or(EditError::NotTimed)?;
        let shifted = IcalRecurDateTime::from_seconds(identity.seconds() + delta);
        let instant = series_instant(shifted, clock);
        let (text, drop) = format_instant(instant, line, clock).ok_or(EditError::NotTimed)?;
        Ok((text, instant, drop))
    };
    let utc_text = |instant: i64| {
        let utc = IcalRecurDateTime::from_seconds(instant);
        format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
            utc.year, utc.month, utc.day, utc.hour, utc.minute, utc.second
        )
    };
    match value.split_once('/') {
        Some((start, end)) if !end.starts_with(['P', 'p']) => {
            let (start_text, start_instant, drop_start) = shift_one(start.trim())?;
            let (end_text, end_instant, drop_end) = shift_one(end.trim())?;
            if drop_start || drop_end {
                // One clock for the whole period: a sibling line
                // without TZID must not leave the local endpoint
                // zoneless, so both endpoints read in UTC.
                Ok((
                    format!("{}/{}", utc_text(start_instant), utc_text(end_instant)),
                    true,
                ))
            } else {
                Ok((format!("{start_text}/{end_text}"), false))
            }
        }
        Some((start, duration)) => {
            let (start_text, _instant, drop) = shift_one(start.trim())?;
            Ok((format!("{start_text}/{duration}"), drop))
        }
        None => {
            let (text, _instant, drop) = shift_one(value)?;
            Ok((text, drop))
        }
    }
}

/// Sets the `name` line's instant, keeping its written form (and dropping
/// its TZID when the form cannot say the instant, as `format_instant`
/// reports).
fn set_line_instant(
    component: &mut IcalCst<'_>,
    name: &str,
    instant: i64,
    clock: &Clock,
) -> Result<(), EditError> {
    let line = prop_line(component, name).ok_or(EditError::NotTimed)?;
    let (text, drop_zone) = format_instant(instant, line, clock).ok_or(EditError::NotTimed)?;
    set_prop(component, name, &text);
    if drop_zone {
        drop_param(component, name, "TZID");
    }
    Ok(())
}

/// New DTSTART and end texts for `start`..`end` on `component`'s lines,
/// each in its line's written form.
fn times_text_on(
    clock: &Clock,
    primary: &IcalCst<'_>,
    start: i64,
    end: i64,
) -> Result<((String, bool), End), EditError> {
    let start_line = prop_line(primary, "DTSTART").ok_or(EditError::NotTimed)?;
    let all_day = !start_line.raw_value_str().contains(['T', 't']);
    if all_day && (start.rem_euclid(86_400) != 0 || end.rem_euclid(86_400) != 0) {
        return Err(EditError::NotTimed);
    }
    let start_text = format_instant(start, start_line, clock).ok_or(EditError::NotTimed)?;
    let end = match prop_line(primary, "DTEND") {
        Some(end_line) => {
            let (text, drop) = format_instant(end, end_line, clock).ok_or(EditError::NotTimed)?;
            End::At(text, drop)
        }
        None if all_day => End::Lasting(format!("P{}D", end.saturating_sub(start) / 86_400)),
        None => End::Lasting(format!("PT{}S", end.saturating_sub(start).max(0))),
    };
    Ok((start_text, end))
}

fn set_prop(component: &mut IcalCst<'_>, name: &str, value: &str) {
    for item in &mut component.items {
        let IcalItem::Prop(line) = item else { continue };
        if line.name.get().eq_ignore_ascii_case(name) {
            line.value.set(&[value]);
            return;
        }
    }
}

/// Drops every `param` parameter from the first property line of `name`.
fn drop_param(component: &mut IcalCst<'_>, name: &str, param: &str) {
    for item in &mut component.items {
        let IcalItem::Prop(line) = item else { continue };
        if line.name.get().eq_ignore_ascii_case(name) {
            line.params
                .retain(|candidate| !candidate.name.get().eq_ignore_ascii_case(param));
            return;
        }
    }
}

/// Removes every property line of `name` from a component.
fn remove_prop(component: &mut IcalCst<'_>, name: &str) {
    component.items.retain(
        |item| !matches!(item, IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case(name)),
    );
}

/// Replaces a component's VALARM children with relative DISPLAY alarms.
fn set_reminders(component: &mut IcalCst<'static>, offsets: &[i64]) {
    component.items.retain(|item| {
        let IcalItem::Component(child) = item else {
            return true;
        };
        if !child
            .begin
            .as_ref()
            .is_some_and(|begin| begin.raw_value_str().eq_ignore_ascii_case("VALARM"))
        {
            return true;
        }
        let action = prop_line(child, "ACTION")
            .map(|line| line.raw_value_str().to_ascii_uppercase())
            .unwrap_or_else(|| "DISPLAY".to_owned());
        !(action == "DISPLAY" || action == "AUDIO")
    });
    for &offset in offsets {
        // Offsets count minutes before the start; a negative one is after it.
        let sign = if offset < 0 { "" } else { "-" };
        let minutes = offset.unsigned_abs();
        let raw = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder\r\nTRIGGER:{sign}PT{minutes}M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let Ok(calendar) = IcalCst::parse(raw.as_bytes()) else {
            continue;
        };
        let alarm = calendar.items.iter().find_map(|item| {
            let IcalItem::Component(event) = item else {
                return None;
            };
            event.items.iter().find_map(|item| {
                let IcalItem::Component(alarm) = item else {
                    return None;
                };
                alarm
                    .begin
                    .as_ref()
                    .is_some_and(|begin| begin.raw_value_str().eq_ignore_ascii_case("VALARM"))
                    .then(|| alarm.clone().into_static())
            })
        });
        if let Some(alarm) = alarm {
            component.push_component(alarm);
        }
    }
}

/// The value of the first `name` property, read as the civil date or
/// date-time as written.
fn civil_of(component: &IcalCst<'_>, name: &str) -> Option<IcalRecurDateTime> {
    let line = prop_line(component, name)?;
    IcalRecurDateTime::parse(line.raw_value_str().trim_end_matches(['Z', 'z']).trim()).ok()
}

/// The Primary VEVENT of a raw calendar, mutable: the one without a
/// RECURRENCE-ID, else the first VEVENT.
fn primary_mut<'r, 'c>(root: &'r mut IcalCst<'c>) -> Option<&'r mut IcalCst<'c>> {
    let mut vevents: Vec<&mut IcalCst<'c>> = root
        .items
        .iter_mut()
        .filter_map(|item| match item {
            IcalItem::Component(child) if is_vevent(child) => Some(&mut **child),
            _ => None,
        })
        .collect();
    if vevents.is_empty() {
        return None;
    }
    let at = vevents
        .iter()
        .position(|event| !has_recurrence_id(event))
        .unwrap_or(0);
    Some(vevents.swap_remove(at))
}

/// Whether a raw component is a VEVENT.
fn is_vevent(component: &IcalCst<'_>) -> bool {
    is_component(component, "VEVENT")
}

/// Whether a raw component's BEGIN names `name`.
fn is_component(component: &IcalCst<'_>, name: &str) -> bool {
    component
        .begin
        .as_ref()
        .is_some_and(|begin| begin.raw_value_str().eq_ignore_ascii_case(name))
}

/// Whether a raw component carries a RECURRENCE-ID.
fn has_recurrence_id(component: &IcalCst<'_>) -> bool {
    prop_line(component, "RECURRENCE-ID").is_some()
}

/// The summaries of a Series and its Overrides, by Override identity.
struct Summaries<'c> {
    series: &'c str,
    overrides: Vec<(IcalRecurDateTime, &'c str)>,
}

impl<'c> Summaries<'c> {
    fn of(
        components: &'c [IcalComponent<'_>],
        timeline: &IcalRecurTimeline,
        zones: &[ical::tz::IcalTz],
    ) -> Self {
        let clock = &timeline.set().zone;
        let mut summaries = Self {
            series: "",
            overrides: Vec::new(),
        };
        for event in events(components) {
            let summary = text(event, IcalPropKind::Summary).unwrap_or_default();
            if !is_override(event) {
                summaries.series = summary;
            } else if let Some(over) = IcalRecurOverride::of_component(event, clock, zones) {
                summaries.overrides.push((over.id, summary));
            }
        }
        summaries
    }

    /// The summary of the Override `over` names, else the Series'.
    fn summary(&self, over: Option<IcalRecurDateTime>) -> String {
        over.and_then(|over| self.overrides.iter().find(|(id, _)| *id == over))
            .map_or(self.series, |(_, summary)| summary)
            .to_owned()
    }
}

/// The last year a window needs time zone rules for.
fn through_year(window: &Range<Timestamp>) -> i32 {
    i32::from(window.end.to_zoned_datetime(TimeZone::UTC).year()) + 1
}

fn events<'c, 'a>(
    components: &'c [IcalComponent<'a>],
) -> impl Iterator<Item = &'c IcalComponent<'a>> {
    components
        .iter()
        .filter(|c| matches!(c.name, IcalComponentName::Kind(IcalComponentKind::VEvent)))
}

/// The organizer and attendees one VEVENT component names.
fn people_in(component: &IcalCst<'_>) -> People {
    let party = |line: &IcalLine<'_>| Party {
        address: line.raw_value_str().trim().to_owned(),
        name: line.param::<CN>().map(Cow::into_owned),
        role: line.param::<ROLE>().map(Cow::into_owned),
        partstat: line.param::<PARTSTAT>().map(Cow::into_owned),
        schedule_status: line.param::<SCHEDULE_STATUS>().map(Cow::into_owned),
        schedule_agent: line.param::<SCHEDULE_AGENT>().map(Cow::into_owned),
    };
    let mut people = People::default();
    for item in &component.items {
        let IcalItem::Prop(line) = item else { continue };
        let name = line.name.get();
        if name.eq_ignore_ascii_case("ORGANIZER") && people.organizer.is_none() {
            people.organizer = Some(party(line));
        } else if name.eq_ignore_ascii_case("ATTENDEE") {
            people.attendees.push(party(line));
        }
    }
    people
}

/// A component without the user's own marks (Reminders and Categories): what
/// its attendees share, and so what decides whether they must hear of an edit.
fn shared_text(component: &IcalCst<'static>) -> String {
    let mut shared = component.clone();
    remove_prop(&mut shared, "CATEGORIES");
    // The user's own Busy/Free mark is no revision of the meeting, even
    // beside a field that was sent unchanged.
    remove_prop(&mut shared, "TRANSP");
    shared.items.retain(|item| {
        !matches!(item, IcalItem::Component(child) if child
            .begin
            .as_ref()
            .is_some_and(|begin| begin.raw_value_str().eq_ignore_ascii_case("VALARM")))
    });
    shared.to_string()
}

/// Applies the attendee edits of `changes` to one component.
fn edit_attendees(component: &mut IcalCst<'static>, changes: &Changes) {
    for change in &changes.attendees {
        let (AttendeeChange::Add { address, .. }
        | AttendeeChange::Remove { address }
        | AttendeeChange::Update { address, .. }
        | AttendeeChange::Resend { address }) = change;
        let names = |item: &IcalItem<'_>| {
            matches!(item, IcalItem::Prop(line)
                if line.name.get().eq_ignore_ascii_case("ATTENDEE")
                    && bare_address(line.raw_value_str().trim())
                        .eq_ignore_ascii_case(bare_address(address)))
        };
        let at = component.items.iter().position(names);
        match (change, at) {
            (AttendeeChange::Add { name, role, .. }, None) => {
                let mut line = address_line("ATTENDEE", address);
                if let Some(name) = name {
                    set_param::<CN>(&mut line, name);
                }
                set_param::<ROLE>(&mut line, role.as_ical());
                set_param::<PARTSTAT>(&mut line, "NEEDS-ACTION");
                set_param::<RSVP>(&mut line, "TRUE");
                let last = component.items.iter().rposition(|item| {
                    matches!(item, IcalItem::Prop(line)
                        if line.name.get().eq_ignore_ascii_case("ATTENDEE"))
                });
                match last {
                    Some(last) => component.items.insert(last + 1, IcalItem::Prop(line)),
                    None => {
                        component.push_line(line);
                    }
                }
            }
            (AttendeeChange::Remove { .. }, Some(_)) => component.items.retain(|one| !names(one)),
            (AttendeeChange::Update { name, role, .. }, Some(at)) => {
                if let IcalItem::Prop(line) = &mut component.items[at] {
                    if let Some(name) = name {
                        set_param::<CN>(line, name);
                    }
                    if let Some(role) = role
                        && !line
                            .param::<ROLE>()
                            .is_some_and(|now| now.eq_ignore_ascii_case(role.as_ical()))
                    {
                        set_param::<ROLE>(line, role.as_ical());
                    }
                }
            }
            (AttendeeChange::Resend { .. }, Some(at)) => {
                if let IcalItem::Prop(line) = &mut component.items[at] {
                    // The failure is history once a new attempt is asked for.
                    line.params
                        .retain(|param| !param.name.get().eq_ignore_ascii_case("SCHEDULE-STATUS"));
                    set_param::<SCHEDULE_FORCE_SEND>(line, "REQUEST");
                }
            }
            // Already there, or already gone.
            _ => {}
        }
    }
}

/// Makes a copied component's attendees freshly invited: nobody but the
/// organizer has answered a new Series, nor has the server sent it yet.
fn forget_answers(component: &mut IcalCst<'static>) {
    let organizer = prop_line(component, "ORGANIZER")
        .map(|line| bare_address(line.raw_value_str().trim()).to_owned());
    for item in &mut component.items {
        let IcalItem::Prop(line) = item else { continue };
        if !line.name.get().eq_ignore_ascii_case("ATTENDEE") {
            continue;
        }
        line.params
            .retain(|param| !param.name.get().eq_ignore_ascii_case("SCHEDULE-STATUS"));
        let organizes = organizer.as_deref().is_some_and(|organizer| {
            organizer.eq_ignore_ascii_case(bare_address(line.raw_value_str().trim()))
        });
        if !organizes && line.param::<PARTSTAT>().is_some() {
            set_param::<PARTSTAT>(line, "NEEDS-ACTION");
        }
    }
}

/// A line whose value is a calendar address.
fn address_line(name: &'static str, address: &str) -> IcalLine<'static> {
    IcalLine::text(name, format!("mailto:{}", bare_address(address)))
}

/// Writes one text parameter of a line, in place when it has it already.
fn set_param<P>(line: &mut IcalLine<'static>, text: &str)
where
    P: for<'v> IcalParamLens<Target<'v> = Cow<'v, str>>,
{
    // Already so, however it is quoted: rewriting it would be a change.
    if line.param::<P>().is_some_and(|now| now == text) {
        return;
    }
    let param = P::encode(&Cow::from(text), line.value.escaper);
    match line.param_mut::<P>() {
        Some(found) => *found = param,
        None => line.params.push(param),
    }
}

/// Removes every parameter called one of `names` in a component (and its
/// subcomponents), answering whether any was there.
fn strip_params(component: &mut IcalCst<'_>, names: &[&str]) -> bool {
    let mut stripped = false;
    for item in &mut component.items {
        match item {
            IcalItem::Prop(line) => {
                let before = line.params.len();
                line.params.retain(|param| {
                    !names
                        .iter()
                        .any(|name| param.name.get().eq_ignore_ascii_case(name))
                });
                stripped |= line.params.len() != before;
            }
            IcalItem::Component(child) => stripped |= strip_params(child, names),
            IcalItem::Opaque(_) => {}
        }
    }
    stripped
}

/// Whether a VEVENT is an Override: it names the Occurrence it replaces.
fn is_override(event: &IcalComponent<'_>) -> bool {
    event
        .props
        .iter()
        .any(|prop| matches!(prop.name, IcalPropName::Kind(IcalPropKind::RecurrenceId)))
}

/// The text of a component's first property of `kind`.
fn text<'c>(component: &'c IcalComponent<'_>, kind: IcalPropKind) -> Option<&'c str> {
    component
        .props
        .iter()
        .find_map(|prop| match (&prop.name, &prop.value) {
            (IcalPropName::Kind(k), IcalValue::Text(text)) if *k == kind => Some(&*text.0),
            _ => None,
        })
}

/// When an instant happens; `None` past the end of jiff's range.
fn when_of(instant: &IcalRecurInstant, display: &TimeZone) -> Option<When> {
    when_at(
        (instant.start, instant.end),
        instant.date,
        instant.floating,
        display,
    )
}

/// A span in seconds as the crate tells it: Floating and All-day times are
/// read as if on UTC, so their seconds are a wall clock reading.
fn when_at(
    (start, end): (i64, i64),
    date: bool,
    floating: bool,
    display: &TimeZone,
) -> Option<When> {
    let wall = |seconds: i64| Some(TimeZone::UTC.to_datetime(timestamp(seconds)?));
    Some(if date {
        When::AllDay {
            start: wall(start)?.date(),
            end: wall(end)?.date(),
        }
    } else if floating {
        let place = |seconds| {
            display
                .to_ambiguous_timestamp(wall(seconds)?)
                .compatible()
                .ok()
        };
        When::Timed {
            start: place(start)?,
            end: place(end)?,
        }
    } else {
        When::Timed {
            start: timestamp(start)?,
            end: timestamp(end)?,
        }
    })
}

/// The crate reaches the year 10000, one past jiff's range.
fn moz_lastack(raw: &[u8]) -> Option<i64> {
    String::from_utf8_lossy(raw)
        .lines()
        .filter_map(|line| {
            let value = line
                .trim()
                .strip_prefix("X-MOZ-LASTACK:")
                .or_else(|| line.trim().strip_prefix("X-MOZ-LASTACK;"))?;
            let value = value.trim().strip_suffix('Z').unwrap_or(value.trim());
            jiff::civil::DateTime::strptime("%Y%m%dT%H%M%S", value)
                .ok()
                .and_then(|civil| civil.to_zoned_datetime(TimeZone::UTC).ok())
                .map(|zoned| zoned.timestamp().as_second())
        })
        .max()
}

fn parse_relative_trigger(text: &str) -> Option<i64> {
    let text = text.trim();
    let before = text.starts_with('-');
    let body = text.trim_start_matches(['-', '+']);
    let body = body.strip_prefix('P')?;
    let mut minutes = 0i64;
    let mut number = String::new();
    for ch in body.chars() {
        if ch.is_ascii_digit() {
            number.push(ch);
            continue;
        }
        // Between the days and the time: `P1DT1H`.
        if ch == 'T' && number.is_empty() {
            continue;
        }
        let value = number.parse::<i64>().ok()?;
        number.clear();
        match ch {
            'W' => minutes += value * 7 * 1440,
            'D' => minutes += value * 1440,
            'H' => minutes += value * 60,
            'M' => minutes += value,
            'S' => minutes += value / 60,
            _ => return None,
        }
    }
    if before {
        Some(minutes)
    } else {
        Some(-minutes)
    }
}

fn timestamp(seconds: i64) -> Option<Timestamp> {
    Timestamp::from_second(seconds).ok()
}

/// The zone an instant's times were written in and its start and end on
/// that clock: the Series' zone, UTC, or the floating clock (no zone).
/// All-day instants have neither.
fn written_clock(
    instant: &IcalRecurInstant,
    set_zone: &ical::recur::set::IcalRecurZone,
    series_zone: Option<&IcalTz>,
) -> (Option<String>, Option<(DateTime, DateTime)>) {
    use ical::recur::set::IcalRecurZone;
    if instant.date {
        return (None, None);
    }
    let wall = |seconds: i64| civil_datetime(IcalRecurDateTime::from_seconds(seconds));
    let pair =
        |read: &dyn Fn(i64) -> Option<DateTime>| Some((read(instant.start)?, read(instant.end)?));
    if instant.floating {
        return (None, pair(&wall));
    }
    match (set_zone, series_zone) {
        (IcalRecurZone::Tz(id), Some(zone)) => (
            Some(id.clone()),
            pair(&|seconds| civil_datetime(zone.local(seconds))),
        ),
        // A Series written in UTC, or an Override whose own clock differs
        // from a floating Series': the UTC wall clock is the written one.
        _ => (Some("UTC".to_owned()), pair(&wall)),
    }
}

/// A crate civil reading as a jiff one; `None` outside jiff's range.
fn civil_datetime(at: IcalRecurDateTime) -> Option<DateTime> {
    DateTime::new(
        i16::try_from(at.year).ok()?,
        i8::try_from(at.month).ok()?,
        i8::try_from(at.day).ok()?,
        i8::try_from(at.hour).ok()?,
        i8::try_from(at.minute).ok()?,
        // A leap second reads as the second before it.
        i8::try_from(at.second.min(59)).ok()?,
        0,
    )
    .ok()
}

/// An Occurrence identity as a RECURRENCE-ID writes it on the Series' clock.
fn recurrence_text(
    id: IcalRecurDateTime,
    date: bool,
    zone: &ical::recur::set::IcalRecurZone,
) -> String {
    if date {
        return format!("{:04}{:02}{:02}", id.year, id.month, id.day);
    }
    let z = if matches!(zone, ical::recur::set::IcalRecurZone::Utc) {
        "Z"
    } else {
        ""
    };
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}{z}",
        id.year, id.month, id.day, id.hour, id.minute, id.second
    )
}

/// The instants `when` starts and ends at; All-day dates run from midnight
/// to midnight in `display`.
fn span(when: When, display: &TimeZone) -> Option<(Timestamp, Timestamp)> {
    match when {
        When::Timed { start, end } => Some((start, end)),
        When::AllDay { start, end } => {
            let midnight = |date: Date| {
                date.to_zoned_datetime(display.clone())
                    .ok()
                    .map(|zoned| zoned.timestamp())
            };
            Some((midnight(start)?, midnight(end)?))
        }
    }
}

/// Whether `start..end` overlaps `window`; a zero-length Occurrence overlaps
/// it when it starts inside it.
fn overlaps(start: Timestamp, end: Timestamp, window: &Range<Timestamp>) -> bool {
    if start == end {
        window.contains(&start)
    } else {
        start < window.end && end > window.start
    }
}

/// Raw bytes that are not an iCalendar Event resource tca can read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError(String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not a readable iCalendar Event resource: {}", self.0)
    }
}

impl std::error::Error for ParseError {}

#[cfg(test)]
mod tests {
    use super::{EventResource, is_task_only};
    use jiff::Timestamp;

    fn event(body: &str) -> EventResource {
        EventResource::parse(format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{body}END:VCALENDAR\r\n"
        ))
        .unwrap()
    }

    fn week() -> std::ops::Range<Timestamp> {
        "2026-12-14T00:00:00Z".parse().unwrap().."2026-12-21T00:00:00Z".parse().unwrap()
    }

    #[test]
    fn a_reminder_names_its_occurrence_on_the_series_clock_without_a_primary() {
        // Two Overrides of a timed Series and no Primary: the first moved
        // to an All-day date, which does not make the Series All-day.
        let overrides = event(
            "BEGIN:VEVENT\r\nUID:orphans@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261215T090000Z\r\nDTSTART;VALUE=DATE:20261215\r\n\
DTEND;VALUE=DATE:20261216\r\nSUMMARY:Moved\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:orphans@tca\r\nDTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261216T090000Z\r\nDTSTART:20261216T090000Z\r\n\
DTEND:20261216T100000Z\r\nSUMMARY:Timed\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
END:VEVENT\r\n",
        );
        let reminders = overrides.reminders(week(), &jiff::tz::TimeZone::UTC);
        assert_eq!(reminders.len(), 1);
        assert_eq!(
            reminders[0].recurrence_id.as_deref(),
            Some("20261216T090000")
        );
    }

    #[test]
    fn an_ended_series_does_not_reach_the_window() {
        let ended = event(
            "BEGIN:VEVENT\r\n\
UID:old@tca\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20260101T100000Z\r\n\
DTEND:20260101T110000Z\r\n\
RRULE:FREQ=WEEKLY;UNTIL=20260131T100000Z\r\n\
END:VEVENT\r\n",
        );
        assert!(!ended.search_span().overlaps(&week()));
        assert!(ended.placed(week(), &jiff::tz::TimeZone::UTC).is_empty());

        let running = event(
            "BEGIN:VEVENT\r\n\
UID:now@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261201T100000Z\r\n\
DTEND:20261201T110000Z\r\n\
RRULE:FREQ=WEEKLY;UNTIL=20261231T100000Z\r\n\
END:VEVENT\r\n",
        );
        assert!(running.search_span().overlaps(&week()));
        assert!(!running.placed(week(), &jiff::tz::TimeZone::UTC).is_empty());
    }

    #[test]
    fn a_generated_occurrence_reads_the_primary_alarms() {
        let series = event(
            "BEGIN:VEVENT\r\n\
UID:series@tca\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20261201T100000Z\r\n\
DTEND:20261201T110000Z\r\n\
RRULE:FREQ=DAILY\r\n\
BEGIN:VALARM\r\n\
ACTION:DISPLAY\r\n\
TRIGGER:-PT15M\r\n\
END:VALARM\r\n\
END:VEVENT\r\n",
        );
        // A generated Occurrence has no Override, but the Primary's alarm
        // fires for it.
        assert_eq!(series.reminder_offsets("20261214T100000Z"), vec![15]);
        assert_eq!(series.reminder_offsets(""), vec![15]);
    }

    #[test]
    fn an_end_relative_alarm_reads_from_the_start() {
        let one = event(
            "BEGIN:VEVENT\r\n\
UID:end@tca\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20261214T140000Z\r\n\
DTEND:20261214T150000Z\r\n\
BEGIN:VALARM\r\n\
ACTION:DISPLAY\r\n\
TRIGGER;RELATED=END:-PT5M\r\n\
END:VALARM\r\n\
END:VEVENT\r\n",
        );
        // Five minutes before the end of the hour is 55 after the start.
        assert_eq!(one.reminder_offsets(""), vec![-55]);
    }

    #[test]
    fn an_alarm_reads_days_with_a_time_and_weeks() {
        let offsets = |trigger: &str| {
            event(&format!(
                "BEGIN:VEVENT\r\n\
UID:long@tca\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20261214T140000Z\r\n\
DTEND:20261214T150000Z\r\n\
BEGIN:VALARM\r\n\
ACTION:DISPLAY\r\n\
TRIGGER:{trigger}\r\n\
END:VALARM\r\n\
END:VEVENT\r\n"
            ))
            .reminder_offsets("")
        };
        assert_eq!(offsets("-P1DT1H"), vec![1500]);
        assert_eq!(offsets("-P1DT1H30M"), vec![1530]);
        assert_eq!(offsets("-P1W"), vec![10080]);
        assert_eq!(offsets("-P1D"), vec![1440]);
        assert_eq!(offsets("-PT15M"), vec![15]);
        // An absolute trigger is no offset.
        assert_eq!(offsets("20261214T130000Z"), Vec::<i64>::new());
    }

    #[test]
    fn an_rdate_or_override_widens_the_span() {
        let with_rdate = event(
            "BEGIN:VEVENT\r\n\
UID:rdate@tca\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20260101T100000Z\r\n\
DTEND:20260101T110000Z\r\n\
RRULE:FREQ=WEEKLY;UNTIL=20260131T100000Z\r\n\
RDATE:20261218T100000Z\r\n\
END:VEVENT\r\n",
        );
        assert!(with_rdate.search_span().overlaps(&week()));

        let with_override = event(
            "BEGIN:VEVENT\r\n\
UID:override@tca\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20260101T100000Z\r\n\
DTEND:20260101T110000Z\r\n\
RRULE:FREQ=WEEKLY;UNTIL=20260131T100000Z\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:override@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261218T100000Z\r\n\
DTSTART:20261218T120000Z\r\n\
DTEND:20261218T130000Z\r\n\
END:VEVENT\r\n",
        );
        assert!(with_override.search_span().overlaps(&week()));
    }

    #[test]
    fn an_unbounded_rule_or_duration_is_never_cut_short() {
        let counted = event(
            "BEGIN:VEVENT\r\n\
UID:count@tca\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20260101T100000Z\r\n\
DTEND:20260101T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=2\r\n\
END:VEVENT\r\n",
        );
        assert!(counted.search_span().overlaps(&week()));

        let duration = event(
            "BEGIN:VEVENT\r\n\
UID:duration@tca\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20260101T100000Z\r\n\
DURATION:PT10H\r\n\
END:VEVENT\r\n",
        );
        assert_eq!(duration.search_span().last, None);
    }

    #[test]
    fn a_one_off_is_judged_by_its_own_span() {
        let one_off = |start: &str, end: &str| {
            event(&format!(
                "BEGIN:VEVENT\r\nUID:one@tca\r\nDTSTAMP:20260101T000000Z\r\n\
DTSTART:{start}\r\nDTEND:{end}\r\nEND:VEVENT\r\n"
            ))
        };
        assert!(
            !one_off("20261201T100000Z", "20261201T110000Z")
                .search_span()
                .overlaps(&week())
        );
        assert!(
            !one_off("20270101T100000Z", "20270101T110000Z")
                .search_span()
                .overlaps(&week())
        );
        assert!(
            one_off("20261218T100000Z", "20261218T110000Z")
                .search_span()
                .overlaps(&week())
        );
    }

    #[test]
    fn a_malformed_until_widens_the_span_instead_of_panicking() {
        let malformed = event(
            "BEGIN:VEVENT\r\n\
UID:malformed@tca\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20260101T100000Z\r\n\
DTEND:20260101T110000Z\r\n\
RRULE:FREQ=WEEKLY;UNTIL=123é456T123456Z\r\n\
END:VEVENT\r\n",
        );
        assert_eq!(malformed.search_span().last, None);
        let _ = malformed.placed(week(), &jiff::tz::TimeZone::UTC);
    }

    #[test]
    fn an_rdate_period_extends_the_span_to_its_end() {
        let january = "2027-01-10T00:00:00Z".parse::<Timestamp>().unwrap()
            .."2027-01-20T00:00:00Z".parse::<Timestamp>().unwrap();
        let period = event(
            "BEGIN:VEVENT\r\n\
UID:period@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261218T090000Z\r\n\
DTEND:20261218T100000Z\r\n\
RDATE:20261218T090000Z/20270118T090000Z\r\n\
END:VEVENT\r\n",
        );
        assert!(period.search_span().overlaps(&january));

        let duration = event(
            "BEGIN:VEVENT\r\n\
UID:duration@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261218T090000Z\r\n\
DTEND:20261218T100000Z\r\n\
RDATE:20261218T090000Z/P30D\r\n\
END:VEVENT\r\n",
        );
        assert!(duration.search_span().overlaps(&january));
    }

    #[test]
    fn a_midnight_override_answers_for_its_date() {
        let event = event(
            "BEGIN:VEVENT\r\n\
UID:midnight@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261201T000000Z\r\n\
DTEND:20261201T010000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=4\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:midnight@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261215T000000Z\r\n\
DTSTART:20261215T000000Z\r\n\
DTEND:20261215T010000Z\r\n\
ATTENDEE;PARTSTAT=DECLINED:mailto:me@example.org\r\n\
END:VEVENT\r\n",
        );
        let people = event.people("20261215");
        assert!(
            people
                .attendees
                .iter()
                .any(|attendee| attendee.partstat.as_deref() == Some("DECLINED"))
        );
    }

    #[test]
    fn task_only_is_decided_by_every_component_in_order() {
        // Both scans must see the whole resource: a shared iterator would
        // hide a VEVENT that travels before the VTODO.
        let malformed_event_then_task = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:broken@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T090000Z\r\n\
DTEND:20261214T091500Z\r\n\
END:VEVENT\r\n\
BEGIN:VTODO\r\n\
UID:task@tca\r\n\
END:VTODO\r\n\
END:VCALENDAR\r\n";
        assert!(!is_task_only(malformed_event_then_task.as_bytes()));

        let task_with_event_text = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VTODO\r\n\
UID:task@tca\r\n\
SUMMARY:A task mentioning BEGIN:VEVENT\r\n\
END:VTODO\r\n\
END:VCALENDAR\r\n";
        assert!(is_task_only(task_with_event_text.as_bytes()));

        assert!(!is_task_only(
            b"free text mentioning BEGIN:VTODO, not iCalendar"
        ));
    }

    #[test]
    fn an_exdated_identity_is_still_generated_by_the_rule() {
        // Generation ignores exclusion: another client's EXDATE must not
        // make the Override beside it look ungenerated.
        let event = event(
            "BEGIN:VEVENT\r\n\
UID:s@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\n\
DTEND:20261215T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=4\r\n\
EXDATE:20261222T100000Z\r\n\
END:VEVENT\r\n",
        );
        assert!(
            event.generated_by_rules(super::IcalRecurDateTime::parse("20261222T100000").unwrap())
        );
    }

    fn calendar(body: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{body}END:VCALENDAR\r\n"
        )
    }

    #[test]
    fn a_file_splits_into_one_resource_per_uid() {
        let file = calendar(
            "BEGIN:VEVENT\r\nUID:one@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nSUMMARY:One\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:two@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261219T100000Z\r\nDTEND:20261219T110000Z\r\nSUMMARY:Two\r\nEND:VEVENT\r\n",
        );
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert!(import.skipped.is_empty());
        let uids: Vec<_> = import
            .events
            .iter()
            .map(|event| event.uid().to_owned())
            .collect();
        assert_eq!(uids, ["one@tca", "two@tca"]);
        assert_eq!(import.events[0].summary().as_deref(), Some("One"));
    }

    #[test]
    fn a_series_and_its_override_stay_under_one_uid() {
        let file = calendar(
            "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Weekly\r\n\
             RRULE:FREQ=WEEKLY;COUNT=4\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             RECURRENCE-ID:20261221T100000Z\r\nDTSTART:20261221T120000Z\r\nDTEND:20261221T130000Z\r\n\
             SUMMARY:Moved\r\nEND:VEVENT\r\n",
        );
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert!(import.skipped.is_empty());
        assert_eq!(import.events.len(), 1);
        let event = &import.events[0];
        assert!(event.is_series());
        assert!(!event.is_all_day());
        // The Series' own DTSTART is the first Occurrence.
        assert_eq!(event.times().unwrap().0, 1_797_242_400);
        let placed = event.placed(
            "2026-12-14T00:00:00Z".parse().unwrap().."2026-12-22T00:00:00Z".parse().unwrap(),
            &jiff::tz::TimeZone::UTC,
        );
        assert_eq!(placed.len(), 2);
        assert!(placed.iter().any(|one| one.occurrence.overridden));
    }

    #[test]
    fn zones_survive_and_method_does_not() {
        let zone = "BEGIN:VTIMEZONE\r\nTZID:Custom/Zone\r\n\
                    BEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0200\r\n\
                    TZOFFSETTO:+0200\r\nTZNAME:CUSTOM\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
        let file = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\nMETHOD:REQUEST\r\n\
             {zone}\
             BEGIN:VEVENT\r\nUID:z@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART;TZID=Custom/Zone:20261218T100000\r\nDTEND;TZID=Custom/Zone:20261218T110000\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert!(import.skipped.is_empty());
        let event = &import.events[0];
        let bytes = String::from_utf8(event.to_bytes()).unwrap();
        assert!(bytes.contains("BEGIN:VTIMEZONE"));
        assert!(bytes.contains("TZID:Custom/Zone"));
        assert!(!bytes.contains("METHOD"));
        assert!(bytes.contains("PRODID:-//tca//tests//EN"));
        // 10:00 at +02:00 is 08:00Z.
        assert_eq!(event.times().unwrap().0, 1_797_580_800);
    }

    #[test]
    fn a_scheduling_message_imports_nothing() {
        for method in ["CANCEL", "REPLY", "REFRESH", "COUNTER", "DECLINECOUNTER"] {
            let file = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\nMETHOD:{method}\r\n\
                 BEGIN:VEVENT\r\nUID:m@tca\r\nDTSTAMP:20260101T000000Z\r\n\
                 DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n\
                 END:VCALENDAR\r\n"
            );
            let import = super::import_calendar(file.as_bytes()).unwrap();
            assert!(import.events.is_empty(), "{method}");
            assert_eq!(import.skipped.len(), 1, "{method}");
            assert!(import.skipped[0].reason.contains(method), "{method}");
        }
        for method in ["PUBLISH", "REQUEST"] {
            let file = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\nMETHOD:{method}\r\n\
                 BEGIN:VEVENT\r\nUID:m@tca\r\nDTSTAMP:20260101T000000Z\r\n\
                 DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n\
                 END:VCALENDAR\r\n"
            );
            let import = super::import_calendar(file.as_bytes()).unwrap();
            assert_eq!(import.events.len(), 1, "{method}");
            let bytes = String::from_utf8(import.events[0].to_bytes()).unwrap();
            assert!(!bytes.contains("METHOD"), "{method}");
        }
    }

    #[test]
    fn a_task_only_file_imports_nothing_and_says_so() {
        let file = calendar("BEGIN:VTODO\r\nUID:t@tca\r\nSUMMARY:Buy milk\r\nEND:VTODO\r\n");
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert!(import.events.is_empty());
        assert!(
            import
                .skipped
                .iter()
                .any(|skip| skip.reason.contains("no Events, only tasks"))
        );
    }

    #[test]
    fn a_broken_group_is_skipped_while_another_imports() {
        let file = calendar(
            // Two Primaries under one UID: RFC 4791 allows one.
            "BEGIN:VEVENT\r\nUID:broken@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:broken@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261219T100000Z\r\nDTEND:20261219T110000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:fine@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261220T100000Z\r\nDTEND:20261220T110000Z\r\nEND:VEVENT\r\n",
        );
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert_eq!(import.events.len(), 1);
        assert_eq!(import.events[0].uid(), "fine@tca");
        assert_eq!(import.skipped.len(), 1);
        assert!(import.skipped[0].reason.contains("can't be read"));
    }

    #[test]
    fn an_event_without_a_start_or_uid_is_skipped() {
        let file = calendar(
            "BEGIN:VEVENT\r\nUID:n@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             SUMMARY:No start\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n",
        );
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert!(import.events.is_empty());
        assert!(
            import
                .skipped
                .iter()
                .any(|skip| skip.reason.contains("no readable start"))
        );
        assert!(
            import
                .skipped
                .iter()
                .any(|skip| skip.reason.contains("without a UID"))
        );
    }

    #[test]
    fn utf16_is_decoded_and_other_bytes_are_refused() {
        let text = calendar(
            "BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n",
        );
        let mut little = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            little.extend(unit.to_le_bytes());
        }
        let import = super::import_calendar(&little).unwrap();
        assert_eq!(import.events.len(), 1);
        let mut big = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            big.extend(unit.to_be_bytes());
        }
        let import = super::import_calendar(&big).unwrap();
        assert_eq!(import.events.len(), 1);

        assert!(super::import_calendar(&[0xFF, 0xFE, 0x00]).is_err());
        assert!(super::import_calendar(&[0x80, 0x81]).is_err());
        assert!(super::import_calendar(b"not a calendar").is_err());
    }

    #[test]
    fn one_unreadable_event_does_not_cost_the_others() {
        let file = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                    BEGIN:VEVENT\r\nUID:good@tca\r\nDTSTAMP:20260101T000000Z\r\n\
                    DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n\
                    BEGIN:VEVENT\r\nUID:broken@tca\r\nDTSTAMP:20260101T000000Z\r\n\
                    this line has no colon\r\nDTSTART:20261219T100000Z\r\nEND:VEVENT\r\n\
                    END:VCALENDAR\r\n";
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert_eq!(import.events.len(), 1);
        assert_eq!(import.events[0].uid(), "good@tca");
        assert!(
            import
                .skipped
                .iter()
                .any(|skip| skip.reason.contains("can't be read"))
        );
        // Garbage is still refused, not recovered into an empty calendar.
        assert!(super::import_calendar(b"not a calendar").is_err());
    }

    #[test]
    fn the_first_occurrence_follows_an_rdate_years_before_dtstart() {
        let event = event(
            "BEGIN:VEVENT\r\n\
             UID:r@tca\r\n\
             DTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261214T100000Z\r\n\
             DTEND:20261214T110000Z\r\n\
             RDATE:20241214T100000Z\r\n\
             EXDATE:20261214T100000Z\r\n\
             END:VEVENT\r\n",
        );
        match event.first_occurrence(&jiff::tz::TimeZone::UTC) {
            Some(super::When::Timed { start, .. }) => assert_eq!(start.as_second(), 1_734_170_400),
            other => panic!("unexpected first occurrence: {other:?}"),
        }
    }

    #[test]
    fn a_malformed_calendar_line_is_reported_not_dropped() {
        let file = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                    this line has no colon\r\n\
                    BEGIN:VEVENT\r\nUID:good@tca\r\nDTSTAMP:20260101T000000Z\r\n\
                    DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n\
                    END:VCALENDAR\r\n";
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert_eq!(import.events.len(), 1);
        assert!(
            import
                .skipped
                .iter()
                .any(|skip| skip.reason.contains("can't be read"))
        );
    }

    #[test]
    fn the_first_occurrence_sees_an_override_moved_earlier() {
        let event = event(
            "BEGIN:VEVENT\r\n\
             UID:m@tca\r\n\
             DTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261214T100000Z\r\n\
             DTEND:20261214T110000Z\r\n\
             RRULE:FREQ=DAILY;COUNT=4\r\n\
             END:VEVENT\r\n\
             BEGIN:VEVENT\r\n\
             UID:m@tca\r\n\
             DTSTAMP:20260101T000000Z\r\n\
             RECURRENCE-ID:20261215T100000Z\r\n\
             DTSTART:20261213T090000Z\r\n\
             DTEND:20261213T100000Z\r\n\
             END:VEVENT\r\n",
        );
        match event.first_occurrence(&jiff::tz::TimeZone::UTC) {
            Some(super::When::Timed { start, .. }) => assert_eq!(start.as_second(), 1_797_152_400),
            other => panic!("unexpected first occurrence: {other:?}"),
        }
    }

    #[test]
    fn the_first_occurrence_skips_an_excluded_start() {
        let event = event(
            "BEGIN:VEVENT\r\n\
             UID:x@tca\r\n\
             DTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261214T100000Z\r\n\
             DTEND:20261214T110000Z\r\n\
             RRULE:FREQ=DAILY;COUNT=3\r\n\
             EXDATE:20261214T100000Z\r\n\
             END:VEVENT\r\n",
        );
        match event.first_occurrence(&jiff::tz::TimeZone::UTC) {
            Some(super::When::Timed { start, .. }) => assert_eq!(start.as_second(), 1_797_328_800),
            other => panic!("unexpected first occurrence: {other:?}"),
        }
    }

    #[test]
    fn only_the_first_calendar_is_read() {
        let file = format!(
            "{}{}",
            calendar(
                "BEGIN:VEVENT\r\nUID:first@tca\r\nDTSTAMP:20260101T000000Z\r\n\
                 DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n"
            ),
            calendar(
                "BEGIN:VEVENT\r\nUID:second@tca\r\nDTSTAMP:20260101T000000Z\r\n\
                 DTSTART:20261219T100000Z\r\nDTEND:20261219T110000Z\r\nEND:VEVENT\r\n"
            ),
        );
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert_eq!(import.events.len(), 1);
        assert_eq!(import.events[0].uid(), "first@tca");
    }

    #[test]
    fn an_all_day_event_stays_all_day() {
        let file = calendar(
            "BEGIN:VEVENT\r\nUID:d@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART;VALUE=DATE:20261218\r\nDTEND;VALUE=DATE:20261219\r\nEND:VEVENT\r\n",
        );
        let import = super::import_calendar(file.as_bytes()).unwrap();
        assert!(import.events[0].is_all_day());
        assert!(!import.events[0].is_series());
        let (start, end) = import.events[0].times().unwrap();
        assert_eq!(start, 1_797_552_000);
        assert_eq!(end, 1_797_638_400);
    }

    #[test]
    fn a_feed_snapshot_keeps_one_resource_per_uid_with_every_zone_and_its_name() {
        let zones = "BEGIN:VTIMEZONE\r\nTZID:Custom/One\r\n\
                     BEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0200\r\n\
                     TZOFFSETTO:+0200\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
                     BEGIN:VTIMEZONE\r\nTZID:Custom/Two\r\n\
                     BEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:-0500\r\n\
                     TZOFFSETTO:-0500\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
        let file = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             X-WR-CALNAME:Public holidays\r\nMETHOD:PUBLISH\r\n{zones}\
             BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART;TZID=Custom/One:20261214T100000\r\nDTEND;TZID=Custom/One:20261214T110000\r\n\
             RRULE:FREQ=WEEKLY;COUNT=4\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:d@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART;VALUE=DATE:20261225\r\nDTEND;VALUE=DATE:20261226\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             RECURRENCE-ID;TZID=Custom/One:20261221T100000\r\n\
             DTSTART;TZID=Custom/One:20261221T120000\r\nDTEND;TZID=Custom/One:20261221T130000\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let snapshot = super::feed_snapshot(file.as_bytes()).unwrap();
        assert_eq!(snapshot.name.as_deref(), Some("Public holidays"));
        assert!(snapshot.complete);
        let uids: Vec<_> = snapshot.events.iter().map(|e| e.uid().to_owned()).collect();
        assert_eq!(uids, ["s@tca", "d@tca"]);
        let series = String::from_utf8(snapshot.events[0].to_bytes()).unwrap();
        assert!(series.contains("TZID:Custom/One") && series.contains("TZID:Custom/Two"));
        assert!(series.contains("RECURRENCE-ID"));
        assert!(!series.contains("METHOD"));
        assert!(snapshot.events[1].is_all_day());
    }

    #[test]
    fn a_feed_snapshot_reads_its_name_as_text() {
        let file = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                    X-WR-CALNAME:Research\\, Design\\; Ops\r\nEND:VCALENDAR\r\n";
        let snapshot = super::feed_snapshot(file.as_bytes()).unwrap();
        assert_eq!(snapshot.name.as_deref(), Some("Research, Design; Ops"));
    }

    #[test]
    fn a_feed_snapshot_refuses_a_calendar_message() {
        for method in ["CANCEL", "REPLY", "REQUEST", "COUNTER", "REFRESH"] {
            let file = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\nMETHOD:{method}\r\n\
                 BEGIN:VEVENT\r\nUID:m@tca\r\nDTSTAMP:20260101T000000Z\r\n\
                 DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n\
                 END:VCALENDAR\r\n"
            );
            match super::feed_snapshot(file.as_bytes()) {
                Err(super::SnapshotError::Message(found)) => assert_eq!(found, method),
                other => panic!("{method}: {other:?}"),
            }
        }
        let empty = calendar("");
        let snapshot = super::feed_snapshot(empty.as_bytes()).unwrap();
        assert!(snapshot.events.is_empty());
        assert!(snapshot.complete);
    }

    #[test]
    fn a_feed_snapshot_ignores_other_components_but_marks_an_unreadable_event() {
        let tasks = calendar(
            "BEGIN:VTODO\r\nUID:t@tca\r\nSUMMARY:Task\r\nEND:VTODO\r\n\
             BEGIN:VEVENT\r\nUID:fine@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261220T100000Z\r\nDTEND:20261220T110000Z\r\nEND:VEVENT\r\n",
        );
        let snapshot = super::feed_snapshot(tasks.as_bytes()).unwrap();
        assert!(snapshot.complete);
        assert_eq!(snapshot.events.len(), 1);

        let broken = calendar(
            "BEGIN:VEVENT\r\nUID:broken@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261218T100000Z\r\nDTEND:20261218T110000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:broken@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261219T100000Z\r\nDTEND:20261219T110000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:fine@tca\r\nDTSTAMP:20260101T000000Z\r\n\
             DTSTART:20261220T100000Z\r\nDTEND:20261220T110000Z\r\nEND:VEVENT\r\n",
        );
        let snapshot = super::feed_snapshot(broken.as_bytes()).unwrap();
        assert!(!snapshot.complete);
        assert_eq!(snapshot.events.len(), 1);
        assert_eq!(snapshot.events[0].uid(), "fine@tca");
    }

    #[test]
    fn a_feed_snapshot_refuses_what_is_no_calendar() {
        assert!(matches!(
            super::feed_snapshot(b"<!DOCTYPE html><html></html>"),
            Err(super::SnapshotError::NotCalendar(_))
        ));
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn edit_and_split_errors_describe_every_variant() {
        for err in [
            EditError::AttendeeGone,
            EditError::NotTimed,
            EditError::NotSeries,
            EditError::OccurrenceGone,
            EditError::UnsupportedRuleShift,
            EditError::UnrepresentableSeriesStart,
            EditError::SeriesKindChange,
            EditError::BadRecurrence,
            EditError::RecurrenceBeforeStart,
            EditError::RecurrenceOnOccurrence,
        ] {
            assert!(!err.to_string().is_empty());
        }
        for err in [
            SplitError::NotSeries,
            SplitError::BadCut,
            SplitError::CutGone,
            SplitError::UnresolvedZone,
        ] {
            assert!(!err.to_string().is_empty());
        }
    }

    #[test]
    fn relative_triggers_read_weeks_days_hours_minutes_seconds_and_refuse_junk() {
        assert_eq!(parse_relative_trigger("-P1W"), Some(10080));
        assert_eq!(parse_relative_trigger("-P1DT1H"), Some(1500));
        assert_eq!(parse_relative_trigger("-PT15M"), Some(15));
        assert_eq!(parse_relative_trigger("-PT90S"), Some(1));
        assert_eq!(parse_relative_trigger("PT30S"), Some(0));
        assert_eq!(parse_relative_trigger("P"), Some(0));
        assert_eq!(parse_relative_trigger("P1X"), None);
        assert_eq!(parse_relative_trigger("nonsense"), None);
        assert_eq!(parse_relative_trigger("--PT5M"), Some(5));
    }

    #[test]
    fn text_unescaping_handles_known_and_unknown_escapes() {
        assert_eq!(unescape_text(r"a\nb\Nc\;d\,e\\f"), "a\nb\nc;d,e\\f");
        assert_eq!(unescape_text(r"keep\xand\"), r"keep\xand\");
    }

    #[test]
    fn ordinal_suffixes_and_weekdays_map_round_trip() {
        let suffixes = [
            (1, "st"),
            (2, "nd"),
            (3, "rd"),
            (4, "th"),
            (11, "th"),
            (12, "th"),
            (13, "th"),
            (21, "st"),
            (22, "nd"),
            (23, "rd"),
            (101, "st"),
            (111, "th"),
            (-1, "st"),
            (-11, "th"),
            (-12, "th"),
            (-13, "th"),
        ];
        for (ordinal, expected) in suffixes {
            assert_eq!(ordinal_suffix(ordinal), expected, "{ordinal}");
        }
        let weekdays = [
            IcalRecurWeekday::Monday,
            IcalRecurWeekday::Tuesday,
            IcalRecurWeekday::Wednesday,
            IcalRecurWeekday::Thursday,
            IcalRecurWeekday::Friday,
            IcalRecurWeekday::Saturday,
            IcalRecurWeekday::Sunday,
        ];
        for (index, weekday) in weekdays.into_iter().enumerate() {
            assert_eq!(iso_of(weekday), index as u8 + 1);
            assert_eq!(weekday_of_iso(index as u8 + 1), weekday);
            assert!(!weekday_name(weekday).is_empty());
        }
        assert_eq!(pretty_date("2026-12-05"), "5 Dec 2026");
        assert_eq!(pretty_date("short"), "short");
        assert_eq!(pretty_date("not-a-date"), "date  not");
    }

    #[test]
    fn moz_lastack_takes_the_latest_readable_acknowledgement() {
        let expected = "2026-12-14T10:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        assert_eq!(
            moz_lastack(
                b"X-MOZ-LASTACK:20261214T095000Z\r\n\
                  X-MOZ-LASTACK:20261214T100000Z\r\n\
                  X-MOZ-LASTACK:not-a-time\r\n\
                  X-OTHER:20261214T110000Z\r\n"
            ),
            Some(expected)
        );
        assert_eq!(moz_lastack(b"X-OTHER:20261214T100000Z\r\n"), None);
    }

    #[test]
    fn a_firing_is_filtered_before_it_becomes_a_reminder() {
        let firing = |repeat, action: Option<&str>, acknowledged, instant| IcalAlarmFiring {
            alarm: 0,
            uid: None,
            over: None,
            occurrence: None,
            repeat,
            action: action.map(str::to_owned),
            instant,
            acknowledged,
        };
        let summaries = Summaries {
            series: "Series",
            overrides: Vec::new(),
        };
        let zone = ical::recur::set::IcalRecurZone::default();
        let at = |seconds| Timestamp::from_second(seconds).unwrap();
        let instant = at(1_700_000_000).as_second();

        assert!(
            reminder_of(
                &firing(1, None, None, instant),
                &summaries,
                None,
                false,
                &zone
            )
            .is_none()
        );
        assert!(
            reminder_of(
                &firing(0, Some("EMAIL"), None, instant),
                &summaries,
                None,
                false,
                &zone
            )
            .is_none()
        );
        assert!(
            reminder_of(
                &firing(0, None, Some(instant), instant),
                &summaries,
                None,
                false,
                &zone
            )
            .is_none()
        );
        assert!(
            reminder_of(
                &firing(0, None, None, instant),
                &summaries,
                Some(instant),
                false,
                &zone
            )
            .is_none()
        );
        let kept = reminder_of(
            &firing(0, Some("DISPLAY"), None, instant),
            &summaries,
            Some(instant - 1),
            false,
            &zone,
        )
        .expect("a display firing is kept");
        assert_eq!(kept.at, at(instant));
        assert_eq!(kept.summary, "Series");
    }

    #[test]
    fn recurrence_view_words_custom_rules_extra_dates_and_exclusions() {
        let event = |body: &str| {
            EventResource::parse(format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                 BEGIN:VEVENT\r\nUID:r@tca\r\nDTSTAMP:20261201T000000Z\r\n\
                 DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\n{body}\
                 END:VEVENT\r\nEND:VCALENDAR\r\n"
            ))
            .unwrap()
        };

        let custom = event("RRULE:FREQ=BOGUS\r\n").recurrence_view(None);
        assert_eq!(custom.kind, RecurrenceKind::Custom);
        assert!(
            custom.summary.starts_with("Custom repeat ("),
            "{}",
            custom.summary
        );

        let extra = event("RDATE:20261216T100000Z,20261218T100000Z\r\nEXDATE:20261217T100000Z\r\n")
            .recurrence_view(None);
        assert_eq!(extra.kind, RecurrenceKind::Custom);
        assert_eq!(
            extra.summary,
            "No repeat rule, plus 2 extra dates, 1 excluded"
        );

        let editable = event("RRULE:FREQ=DAILY;COUNT=3\r\n").recurrence_view(None);
        assert_eq!(editable.kind, RecurrenceKind::Editable);
        assert!(editable.rule.is_some());
    }

    #[test]
    fn search_span_gives_up_on_malformed_or_unbounded_rdate_values() {
        let event = |rdate: &str| {
            EventResource::parse(format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                 BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
                 DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\n\
                 RDATE:{rdate}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            ))
            .unwrap()
        };
        for value in [
            "2026121",
            "notadate",
            "20261214/P1X",
            "20261214/P1M",
            "20261214/notadate",
        ] {
            assert_eq!(event(value).search_span(), SearchSpan::UNBOUNDED, "{value}");
        }
        let bounded = event("20261220/20261221");
        assert!(bounded.search_span().overlaps(
            &(Timestamp::from_second(1_798_000_000).unwrap()
                ..Timestamp::from_second(1_799_000_000).unwrap())
        ));
    }

    #[test]
    fn import_and_feed_snapshots_name_non_event_components_and_refuse_messages() {
        let file = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
            BEGIN:VEVENT\r\nUID:e@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Event\r\n\
            END:VEVENT\r\n\
            BEGIN:VTODO\r\nUID:t@tca\r\nSUMMARY:Task\r\nEND:VTODO\r\n\
            BEGIN:VJOURNAL\r\nUID:j@tca\r\nSUMMARY:Journal\r\nEND:VJOURNAL\r\n\
            BEGIN:VFREEBUSY\r\nUID:f@tca\r\nEND:VFREEBUSY\r\n\
            BEGIN:VUNKNOWN\r\nUID:u@tca\r\nEND:VUNKNOWN\r\n\
            END:VCALENDAR\r\n";
        let import = import_calendar(file.as_bytes()).unwrap();
        assert_eq!(import.events.len(), 1);
        let reasons: Vec<_> = import
            .skipped
            .iter()
            .map(|skip| skip.reason.as_str())
            .collect();
        assert!(reasons.contains(&"a task can't be imported"), "{reasons:?}");
        assert!(
            reasons.contains(&"a journal entry can't be imported"),
            "{reasons:?}"
        );
        assert!(
            reasons.contains(&"free/busy data can't be imported"),
            "{reasons:?}"
        );
        assert!(
            reasons.contains(&"a VUNKNOWN component can't be imported"),
            "{reasons:?}"
        );

        let message = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
            METHOD:CANCEL\r\nBEGIN:VEVENT\r\nUID:e@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert!(matches!(
            feed_snapshot(message.as_bytes()),
            Err(SnapshotError::Message(method)) if method == "CANCEL"
        ));
    }

    #[test]
    fn an_invitation_to_a_single_occurrence_without_a_primary_reports_none() {
        let event = EventResource::parse(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:o@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             RECURRENCE-ID:20261214T100000Z\r\n\
             DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        let view = event.recurrence_view(None);
        assert_eq!(view.kind, RecurrenceKind::None);
        assert_eq!(view.effective_weekdays, None);
    }
}

#[cfg(test)]
mod edit_coverage_tests {
    use super::*;

    fn event(body: &str) -> EventResource {
        EventResource::parse(format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:e@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Event\r\n\
             {body}END:VEVENT\r\nEND:VCALENDAR\r\n"
        ))
        .unwrap()
    }

    fn series() -> EventResource {
        event("RRULE:FREQ=DAILY;COUNT=3\r\n")
    }

    #[test]
    fn composing_refuses_out_of_range_times_and_bad_all_day_dates() {
        let stamp = "2026-12-14T10:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        let bad_time = EventResource::compose(
            "c@tca",
            stamp,
            &Changes {
                times: Some((i64::MAX, i64::MAX)),
                ..Default::default()
            },
            "UTC",
        );
        assert!(bad_time.is_err());
        let bad_date = EventResource::compose_all_day(
            "c@tca",
            stamp,
            &Changes::default(),
            "not-a-date",
            "2026-12-15",
        );
        assert!(bad_date.is_err());
        let fine = EventResource::compose_all_day(
            "c@tca",
            stamp,
            &Changes::default(),
            "2026-12-14",
            "2026-12-15",
        )
        .unwrap();
        assert!(String::from_utf8(fine).unwrap().contains("VALUE=DATE"));
    }

    #[test]
    fn updating_timed_and_all_day_events_with_duration_writes_an_end() {
        let timed = EventResource::parse(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:d@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:20261214T100000Z\r\nDURATION:PT1H\r\nSUMMARY:Timed\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        let mut edited = timed.clone();
        edited
            .try_apply(&Edit::Update(Changes {
                times: Some((
                    "2026-12-14T10:00:00Z"
                        .parse::<Timestamp>()
                        .unwrap()
                        .as_second(),
                    "2026-12-14T11:30:00Z"
                        .parse::<Timestamp>()
                        .unwrap()
                        .as_second(),
                )),
                ..Default::default()
            }))
            .unwrap();
        let text = String::from_utf8(edited.to_bytes()).unwrap();
        assert!(text.contains("DURATION:PT5400S"), "{text}");

        let all_day = EventResource::parse(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART;VALUE=DATE:20261214\r\nDURATION:P1D\r\nSUMMARY:All day\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        let mut edited = all_day.clone();
        edited
            .try_apply(&Edit::Update(Changes {
                times: Some((
                    "2026-12-14T00:00:00Z"
                        .parse::<Timestamp>()
                        .unwrap()
                        .as_second(),
                    "2026-12-16T00:00:00Z"
                        .parse::<Timestamp>()
                        .unwrap()
                        .as_second(),
                )),
                all_day: true,
                ..Default::default()
            }))
            .unwrap();
        let text = String::from_utf8(edited.to_bytes()).unwrap();
        assert!(text.contains("DURATION:P2D"), "{text}");
    }

    #[test]
    fn override_and_exclusion_refusals_cover_their_errors() {
        let mut s = series();
        assert_eq!(
            s.apply_override(
                "20261215T100000Z",
                &Changes {
                    kind: Some(Kind::AllDay),
                    ..Default::default()
                }
            ),
            Err(EditError::SeriesKindChange)
        );
        assert_eq!(
            s.apply_override(
                "20261215T100000Z",
                &Changes {
                    recurrence: Some(RecurrenceChange::Remove),
                    ..Default::default()
                }
            ),
            Err(EditError::RecurrenceOnOccurrence)
        );
        assert_eq!(
            s.apply_override(
                "20261215T100000Z",
                &Changes {
                    times: Some((0, 86_400)),
                    all_day: true,
                    ..Default::default()
                }
            ),
            Err(EditError::NotTimed)
        );
        assert_eq!(
            s.apply_override("not-a-time", &Changes::default()),
            Err(EditError::NotTimed)
        );

        assert_eq!(s.drop_override("not-a-time"), Err(EditError::NotTimed));
        assert_eq!(s.exclude_occurrence("not-a-time"), Err(EditError::NotTimed));
        assert_eq!(s.truncate_at("not-a-time"), Err(SplitError::BadCut));
        assert_eq!(s.ends_before("not-a-time"), Err(SplitError::BadCut));
        assert_eq!(s.truncate_bound("not-a-time"), Err(SplitError::BadCut));
        assert_eq!(
            s.split_tail("not-a-time", "tail@tca"),
            Err(SplitError::BadCut)
        );

        let mut one_off = event("");
        assert_eq!(
            one_off.truncate_at("20261214T100000Z"),
            Err(SplitError::NotSeries)
        );
        assert_eq!(
            one_off.split_tail("20261214T100000Z", "tail@tca"),
            Err(SplitError::NotSeries)
        );

        let mut unresolved = EventResource::parse(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:u@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART;TZID=No/Such:20261214T100000\r\nDTEND;TZID=No/Such:20261214T110000\r\n\
             RRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Unresolved\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        assert_eq!(
            unresolved.ends_before("20261215T100000"),
            Err(SplitError::UnresolvedZone)
        );
        assert_eq!(
            unresolved.truncate_at("20261215T100000"),
            Err(SplitError::UnresolvedZone)
        );
    }

    #[test]
    fn retiming_a_tail_covers_kind_change_bad_cut_and_overrides() {
        let s = series();
        let mut tail =
            EventResource::parse(s.split_tail("20261215T100000Z", "tail@tca").unwrap()).unwrap();
        assert_eq!(
            s.retime_tail(
                &mut tail,
                "20261215T100000Z",
                &Changes {
                    kind: Some(Kind::AllDay),
                    times: Some((0, 86_400)),
                    ..Default::default()
                }
            ),
            Err(EditError::SeriesKindChange)
        );
        assert_eq!(
            s.retime_tail(
                &mut tail,
                "not-a-time",
                &Changes {
                    times: Some((0, 3600)),
                    ..Default::default()
                }
            ),
            Err(EditError::NotTimed)
        );
        s.retime_tail(
            &mut tail,
            "20261215T100000Z",
            &Changes {
                times: Some((
                    "2026-12-15T11:00:00Z"
                        .parse::<Timestamp>()
                        .unwrap()
                        .as_second(),
                    "2026-12-15T12:00:00Z"
                        .parse::<Timestamp>()
                        .unwrap()
                        .as_second(),
                )),
                ..Default::default()
            },
        )
        .unwrap();
        let text = String::from_utf8(tail.to_bytes()).unwrap();
        assert!(text.contains("20261215T110000Z"), "{text}");
    }

    #[test]
    fn setting_reminders_replaces_missing_and_unsupported_actions() {
        let mut alarm = event(
            "BEGIN:VALARM\r\nDESCRIPTION:No action\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\n\
             BEGIN:VALARM\r\nACTION:EMAIL\r\nDESCRIPTION:Mail\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\n",
        );
        alarm
            .try_apply(&Edit::Update(Changes {
                reminders: Some(vec![7, -3]),
                ..Default::default()
            }))
            .unwrap();
        assert_eq!(alarm.reminder_offsets(""), vec![-3, 7]);
        assert!(
            String::from_utf8(alarm.to_bytes())
                .unwrap()
                .contains("ACTION:EMAIL")
        );
    }

    #[test]
    fn updating_attendees_roles_and_resending_sets_schedule_params() {
        let mut invited = event(
            "ORGANIZER:mailto:me@example.org\r\n\
             ATTENDEE;CN=Ann;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;SCHEDULE-STATUS=2.0:mailto:ann@example.org\r\n",
        );
        invited
            .try_apply(&Edit::Update(Changes {
                attendees: vec![AttendeeChange::Update {
                    address: "ann@example.org".into(),
                    name: Some("Ann".into()),
                    role: Some(AttendeeRole::Optional),
                }],
                ..Default::default()
            }))
            .unwrap();
        let text = String::from_utf8(invited.to_bytes()).unwrap();
        assert!(text.contains("ROLE=OPT-PARTICIPANT"), "{text}");

        invited
            .try_apply(&Edit::Update(Changes {
                attendees: vec![AttendeeChange::Resend {
                    address: "ann@example.org".into(),
                }],
                ..Default::default()
            }))
            .unwrap();
        let text = String::from_utf8(invited.to_bytes())
            .unwrap()
            .replace("\r\n ", "");
        assert!(text.contains("SCHEDULE-FORCE-SEND=REQUEST"), "{text}");
        assert!(!text.contains("SCHEDULE-STATUS"), "{text}");
    }

    #[test]
    fn recurrence_view_words_monthly_and_yearly_until_and_custom_weekdays() {
        let monthly = event("RRULE:FREQ=MONTHLY;BYMONTHDAY=15;UNTIL=20261215T100000Z\r\n");
        let view = monthly.recurrence_view(None);
        assert!(view.summary.contains("Monthly"), "{}", view.summary);
        let yearly = event("RRULE:FREQ=YEARLY;UNTIL=20271215T100000Z\r\n");
        let view = yearly.recurrence_view(None);
        assert!(view.summary.contains("Yearly"), "{}", view.summary);
        let weekly = event("RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR\r\n");
        let view = weekly.recurrence_view(None);
        assert_eq!(view.kind, RecurrenceKind::Editable);
    }
}

#[cfg(test)]
mod more_coverage_tests {
    use super::*;

    fn ics(body: &str) -> EventResource {
        EventResource::parse(format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             {body}END:VCALENDAR\r\n"
        ))
        .unwrap()
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn calendar_reminders_fire_for_timed_floating_all_day_and_silenced_events() {
        let window = at("2026-12-14T09:54:59Z")..at("2026-12-14T09:55:01Z");
        let timed = ics("BEGIN:VEVENT\r\nUID:t@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Timed\r\nEND:VEVENT\r\n");
        let calendar = CalendarReminder {
            timed: Some(5),
            all_day: Some(60),
            silenced: false,
        };
        let fired = timed.reminders_with_calendar(window.clone(), &TimeZone::UTC, calendar);
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].at, at("2026-12-14T09:55:00Z"));
        let clocked =
            timed.reminders_with_calendar_clocked(window.clone(), &TimeZone::UTC, calendar);
        assert_eq!(clocked[0].wall, None);

        let floating = ics("BEGIN:VEVENT\r\nUID:f@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000\r\nDTEND:20261214T110000\r\nSUMMARY:Floating\r\nEND:VEVENT\r\n");
        let fired = floating.reminders_clocked(window.clone(), &TimeZone::UTC);
        assert!(fired.is_empty());
        let fired =
            floating.reminders_with_calendar_clocked(window.clone(), &TimeZone::UTC, calendar);
        assert_eq!(fired.len(), 1);
        assert!(fired[0].wall.is_some());

        let all_day = ics("BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART;VALUE=DATE:20261215\r\nDTEND;VALUE=DATE:20261216\r\nSUMMARY:Day\r\nEND:VEVENT\r\n");
        let day_window = at("2026-12-14T22:59:59Z")..at("2026-12-14T23:00:01Z");
        assert_eq!(
            all_day
                .reminders_with_calendar(day_window, &TimeZone::UTC, calendar)
                .len(),
            1
        );

        let alarmed = ics(
            "BEGIN:VEVENT\r\nUID:alarm@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Alarm\r\n\
            BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VEVENT\r\n",
        );
        let alarm_window = at("2026-12-14T09:49:59Z")..at("2026-12-14T09:50:01Z");
        let own = alarmed.reminders_with_calendar(alarm_window, &TimeZone::UTC, calendar);
        assert_eq!(own[0].at, at("2026-12-14T09:50:00Z"));
        let silenced = CalendarReminder {
            silenced: true,
            ..calendar
        };
        let replaced = alarmed.reminders_with_calendar(window, &TimeZone::UTC, silenced);
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].at, at("2026-12-14T09:55:00Z"));
    }

    #[test]
    fn reminder_plans_prefer_alarms_unless_silenced_or_absent() {
        let alarmed = ics("BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Alarm\r\n\
            BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VEVENT\r\n");
        let calendar = CalendarReminder {
            timed: Some(5),
            all_day: Some(60),
            silenced: false,
        };
        let plan = alarmed.reminder_plan("", false, calendar);
        assert_eq!(plan.len(), 1);
        assert!(!plan[0].from_calendar);
        let plan = alarmed.reminder_plan(
            "",
            false,
            CalendarReminder {
                silenced: true,
                ..calendar
            },
        );
        assert_eq!(plan[0].minutes, 5);
        assert!(plan[0].from_calendar);
        let plain = ics("BEGIN:VEVENT\r\nUID:p@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Plain\r\nEND:VEVENT\r\n");
        let plan = plain.reminder_plan("", true, calendar);
        assert_eq!(plan[0].minutes, 60);
        assert!(plan[0].from_calendar);
    }

    #[test]
    fn frequency_names_and_wall_helpers_cover_their_fallbacks() {
        assert_eq!(RecurrenceFrequency::Yearly.as_ical(), "YEARLY");
        assert_eq!(
            wall_of(&TimeZone::UTC, at("2026-12-14T10:00:00Z")),
            at("2026-12-14T10:00:00Z").as_second()
        );
        assert_eq!(
            wall_of(
                &TimeZone::get("Europe/Berlin").unwrap(),
                at("2026-12-14T10:00:00Z")
            ),
            at("2026-12-14T10:00:00Z").as_second() + 3600
        );
    }

    #[test]
    fn search_span_refuses_missing_start_and_bare_periods_and_import_skips_journal_only() {
        let no_start = ics(
            "BEGIN:VEVENT\r\nUID:n@tca\r\nDTSTAMP:20261201T000000Z\r\nSUMMARY:No start\r\nEND:VEVENT\r\n",
        );
        assert_eq!(no_start.search_span(), SearchSpan::UNBOUNDED);
        let bare_period = ics("BEGIN:VEVENT\r\nUID:p@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nRDATE:20261214/1234567\r\n\
            SUMMARY:Bare\r\nEND:VEVENT\r\n");
        assert_eq!(bare_period.search_span(), SearchSpan::UNBOUNDED);

        let journal = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
            BEGIN:VJOURNAL\r\nUID:j@tca\r\nSUMMARY:Journal\r\nEND:VJOURNAL\r\nEND:VCALENDAR\r\n";
        let import = import_calendar(journal.as_bytes()).unwrap();
        assert!(import.events.is_empty());
        assert_eq!(import.skipped[0].reason, "The file holds no Events");
    }
}

#[cfg(test)]
mod more_edit_coverage_tests {
    use super::*;

    fn parse(body: &str) -> EventResource {
        EventResource::parse(format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             {body}END:VCALENDAR\r\n"
        ))
        .unwrap()
    }

    const SERIES: &str = "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
        DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Series\r\n\
        RRULE:FREQ=DAILY;COUNT=4\r\nEND:VEVENT\r\n";

    #[test]
    fn kind_switch_errors_are_reported_for_series_and_bare_events() {
        let mut series = parse(SERIES);
        let start = "2026-12-14T10:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        let end = "2026-12-14T11:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        assert_eq!(
            series.try_apply(&Edit::Update(Changes {
                kind: Some(Kind::Timed("UTC".into())),
                times: Some((start, end)),
                ..Default::default()
            })),
            Err(EditError::SeriesKindChange)
        );

        let mut no_start = parse(
            "BEGIN:VEVENT\r\nUID:n@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            SUMMARY:No start\r\nEND:VEVENT\r\n",
        );
        assert_eq!(
            no_start.try_apply(&Edit::Update(Changes {
                kind: Some(Kind::Timed("UTC".into())),
                times: Some((start, end)),
                ..Default::default()
            })),
            Err(EditError::NotTimed)
        );

        let mut all_day = parse(
            "BEGIN:VEVENT\r\nUID:d@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART;VALUE=DATE:20261214\r\nDTEND;VALUE=DATE:20261215\r\nSUMMARY:Day\r\n\
            END:VEVENT\r\n",
        );
        assert_eq!(
            all_day.try_apply(&Edit::Update(Changes {
                times: Some((start + 60, end + 60)),
                all_day: true,
                ..Default::default()
            })),
            Err(EditError::NotTimed)
        );
    }

    #[test]
    fn shifting_a_series_moves_rdate_periods_and_durations() {
        let mut series = parse(
            "BEGIN:VEVENT\r\nUID:r@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:RDates\r\n\
            RRULE:FREQ=DAILY;COUNT=2\r\n\
            RDATE:20261220T100000Z/20261221T100000Z\r\n\
            RDATE:20261222T100000Z/PT1H\r\nEND:VEVENT\r\n",
        );
        let start = "2026-12-14T11:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        let end = "2026-12-14T12:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        series
            .try_apply(&Edit::Update(Changes {
                times: Some((start, end)),
                ..Default::default()
            }))
            .unwrap();
        let text = String::from_utf8(series.to_bytes()).unwrap();
        assert!(text.contains("20261220T110000Z/20261221T110000Z"), "{text}");
        assert!(text.contains("20261222T110000/PT1H"), "{text}");
    }

    #[test]
    fn an_override_can_be_dropped_and_a_series_can_be_truncated_and_split() {
        let mut series = parse(SERIES);
        series
            .apply_override(
                "20261215T100000Z",
                &Changes {
                    summary: Some("Changed".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            String::from_utf8(series.to_bytes())
                .unwrap()
                .contains("RECURRENCE-ID:20261215T100000Z")
        );
        series.drop_override("20261215T100000Z").unwrap();
        assert!(
            !String::from_utf8(series.to_bytes())
                .unwrap()
                .contains("RECURRENCE-ID")
        );

        let mut to_truncate = parse(SERIES);
        to_truncate.truncate_at("20261216T100000Z").unwrap();
        assert_eq!(
            to_truncate
                .placed(
                    "2026-12-13T00:00:00Z".parse().unwrap()
                        .."2026-12-20T00:00:00Z".parse().unwrap(),
                    &TimeZone::UTC
                )
                .len(),
            2
        );

        let tail = series.split_tail("20261216T100000Z", "tail@tca").unwrap();
        assert!(String::from_utf8(tail).unwrap().contains("UID:tail@tca"));
    }

    #[test]
    fn meeting_links_are_found_in_text_and_plain_urls_are_not_meetings() {
        let with_meeting = parse(
            "BEGIN:VEVENT\r\nUID:m@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Meeting\r\n\
            DESCRIPTION:Join <https://meet.jit.si/team-standup>.\r\nEND:VEVENT\r\n",
        );
        assert_eq!(
            with_meeting.meeting_url("").as_deref(),
            Some("https://meet.jit.si/team-standup")
        );
        let plain = parse(
            "BEGIN:VEVENT\r\nUID:p@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Plain\r\n\
            DESCRIPTION:See https://example.org/docs.\r\nEND:VEVENT\r\n",
        );
        assert_eq!(plain.meeting_url(""), None);
    }

    #[test]
    fn override_standing_checks_refuse_an_excluded_occurrence() {
        let mut series = parse(SERIES);
        series.exclude_occurrence("20261215T100000Z").unwrap();
        let err = series
            .apply_override(
                "20261215T100000Z",
                &Changes {
                    summary: Some("Hidden".into()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert_eq!(err, EditError::OccurrenceGone);
    }

    #[test]
    fn update_with_a_duration_or_without_dtend_keeps_seconds() {
        let mut timed = parse(
            "BEGIN:VEVENT\r\nUID:t@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T100000Z\r\nSUMMARY:Running\r\nEND:VEVENT\r\n",
        );
        let start = "2026-12-14T10:30:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        let end = "2026-12-14T11:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        timed
            .try_apply(&Edit::Update(Changes {
                times: Some((start, end)),
                ..Default::default()
            }))
            .unwrap();
        let text = String::from_utf8(timed.to_bytes()).unwrap();
        assert!(text.contains("PT1800S"), "{text}");
    }
}
