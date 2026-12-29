// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! An organizer's change to an Invitation's time, place or repeat, told
//! in the popover until the user dismisses it, and in words, once, as a
//! desktop notification when sync brings it in.

use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};
use serde::{Deserialize, Serialize};

use crate::{
    api::display_zone,
    contract::{ApiError, Moment, OccurrenceId, find_event},
    ical::{EventResource, Moved, RepeatSummary, When},
    store::{ArrivedChange, LocalEvent, Store},
    views::moments,
};

/// How far ahead a Series' next Occurrence is looked for.
const NEXT_REACH: SignedDuration = SignedDuration::from_hours(24 * 400);

/// What of an Event changed.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangedPart {
    /// A one-off Event.
    Event,
    /// Every Occurrence.
    Series,
    /// A single Occurrence.
    Occurrence,
}

/// A start and end, told in the Display zone.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeSpan {
    pub start: Moment,
    pub end: Moment,
}

#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeChange {
    pub from: TimeSpan,
    pub to: TimeSpan,
}

/// `null` on a side without a place.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceChange {
    pub from: Option<String>,
    pub to: Option<String>,
}

/// How the Event repeats (as [`crate::ical::RecurrenceView`]'s summary),
/// without its end.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepeatChange {
    pub from: RepeatSummary,
    pub to: RepeatSummary,
}

/// A changed time, place or repeat of an Invitation.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvitationChange {
    pub part: ChangedPart,
    /// The changed Occurrence's identity; `null` for the whole Event.
    pub recurrence_id: Option<String>,
    /// When it was before the change; a Series' first Occurrence, or the one
    /// at which another was Split off it.
    pub before: TimeSpan,
    pub time: Option<TimeChange>,
    pub location: Option<PlaceChange>,
    pub repeat: Option<RepeatChange>,
}

/// A desktop notification about a change that just arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvitationNotice {
    /// The Occurrence it opens.
    pub id: OccurrenceId,
    pub title: String,
    pub body: String,
}

/// The changes to `local` the user has not dismissed.
pub(crate) fn unseen(local: &LocalEvent, display: &TimeZone) -> Vec<Moved> {
    local
        .last_seen
        .as_ref()
        .map(|seen| local.event.moved_since(seen, display))
        .unwrap_or_default()
}

fn part(event: &EventResource, moved: &Moved) -> ChangedPart {
    match moved.recurrence_id {
        Some(_) => ChangedPart::Occurrence,
        None if event.is_series() => ChangedPart::Series,
        None => ChangedPart::Event,
    }
}

/// `moved` as the popover gets it.
pub(crate) fn describe(
    event: &EventResource,
    moved: &[Moved],
    display: &TimeZone,
) -> Vec<InvitationChange> {
    let span = |when| {
        let (start, end) = moments(when, display.iana_name(), None, display);
        TimeSpan { start, end }
    };
    moved
        .iter()
        .map(|one| InvitationChange {
            part: part(event, one),
            recurrence_id: one.recurrence_id.clone(),
            before: span(one.before),
            time: one.when.map(|(from, to)| TimeChange {
                from: span(from),
                to: span(to),
            }),
            location: one
                .location
                .clone()
                .map(|(from, to)| PlaceChange { from, to }),
            repeat: one
                .repeat
                .clone()
                .map(|(from, to)| RepeatChange { from, to }),
        })
        .collect()
}

/// Settles the changes of the Event `id` names as seen, if they are still
/// the ones `shown`: a newer one that arrived meanwhile stays.
pub fn dismiss_invitation_changes(
    store: &Store,
    id: &OccurrenceId,
    shown: &[InvitationChange],
    zone: &str,
) -> Result<(), ApiError> {
    let display = display_zone(zone)?;
    let local = find_event(store, id)?;
    if describe(&local.event, &unseen(&local, &display), &display) == shown {
        store.forget_last_seen(local.calendar, &local.href)?;
    }
    Ok(())
}

/// The notifications for the changes sync brought in since the last call,
/// each told once. An Event no longer shown gets none.
pub fn take_invitation_notices(
    store: &Store,
    zone: &str,
    now: Timestamp,
) -> Result<Vec<InvitationNotice>, ApiError> {
    let display = display_zone(zone)?;
    Ok(store
        .take_arrived_changes()
        .into_iter()
        .filter_map(|arrived| notice(store, &arrived, &display, now))
        .collect())
}

fn notice(
    store: &Store,
    arrived: &ArrivedChange,
    display: &TimeZone,
    now: Timestamp,
) -> Option<InvitationNotice> {
    let event = &arrived.now;
    let moved = event.moved_since(&arrived.before, display);
    let first = moved.first()?;
    let recurrence_id = match &first.recurrence_id {
        Some(identity) => Some(identity.clone()),
        None => next_identity(event, display, now),
    };
    let id = OccurrenceId {
        calendar_id: arrived.calendar.raw(),
        uid: event.uid().to_owned(),
        recurrence_id,
    };
    find_event(store, &id).ok()?;
    let mut lines = Vec::new();
    for one in &moved {
        let subject = match part(event, one) {
            ChangedPart::Event => String::new(),
            ChangedPart::Series => "Series: ".into(),
            ChangedPart::Occurrence => {
                format!(
                    "Occurrence of {}: ",
                    day_text(first_day(one.before, display))
                )
            }
        };
        if let Some((from, to)) = one.when {
            lines.push(format!(
                "{subject}New time: {} (was {})",
                when_text(to, display),
                when_text(from, display)
            ));
        }
        if let Some((from, to)) = &one.location {
            let place = |place: &Option<String>| place.clone().unwrap_or_else(|| "no place".into());
            lines.push(format!(
                "{subject}New place: {} (was {})",
                place(to),
                place(from)
            ));
        }
        if let Some((from, to)) = &one.repeat {
            lines.push(format!("{subject}New repeat: {to} (was {from})"));
        }
    }
    let written = event.written_or_whole(id.recurrence_id.as_deref());
    Some(InvitationNotice {
        id,
        title: event
            .occurrence_summary(&written)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Invitation".into()),
        body: lines.join("\n"),
    })
}

/// The Series' next Occurrence, or its last one near its start when none is
/// ahead; `None` for a one-off Event.
fn next_identity(event: &EventResource, display: &TimeZone, now: Timestamp) -> Option<String> {
    if !event.is_series() {
        return None;
    }
    let year_from = |at: Timestamp| Some(at..at.checked_add(NEXT_REACH).ok()?);
    let next = event
        .placed(year_from(now)?, display)
        .into_iter()
        .next()
        .or_else(|| {
            let (start, _) = event.times()?;
            let start = Timestamp::from_second(start.saturating_sub(2 * 86_400)).ok()?;
            event.placed(year_from(start)?, display).pop()
        })?;
    next.recurrence_id
}

fn first_day(when: When, display: &TimeZone) -> Date {
    match when {
        When::AllDay { start, .. } => start,
        When::Timed { start, .. } => display.to_datetime(start).date(),
    }
}

fn day_text(day: Date) -> String {
    day.strftime("%a %-d %b %Y").to_string()
}

fn when_text(when: When, display: &TimeZone) -> String {
    match when {
        When::AllDay { start, end } => {
            // The end is exclusive.
            let last = end.yesterday().unwrap_or(end);
            if last <= start {
                day_text(start)
            } else {
                format!("{} – {}", day_text(start), day_text(last))
            }
        }
        When::Timed { start, end } => {
            let (start, end) = (display.to_datetime(start), display.to_datetime(end));
            let from = format!("{}, {}", day_text(start.date()), start.strftime("%H:%M"));
            if start.date() == end.date() {
                format!("{from}–{}", end.strftime("%H:%M"))
            } else {
                format!(
                    "{from} – {}, {}",
                    day_text(end.date()),
                    end.strftime("%H:%M")
                )
            }
        }
    }
}
