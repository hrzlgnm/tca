// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! An organizer's change to an Invitation's time, place or repeat, told
//! in the popover until the user dismisses it, and once as a desktop
//! notification when sync brings it in.

use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};

use crate::{
    api::display_zone,
    contract::{ApiError, Moment, OccurrenceId, find_event},
    ical::{EventResource, Moved, RepeatSummary},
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

/// A desktop notification about changes that just arrived, for the shell to
/// word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvitationNotice {
    /// The Occurrence it opens.
    pub id: OccurrenceId,
    /// `None` for an Event without a title.
    pub title: Option<String>,
    pub changes: Vec<InvitationChange>,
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
    let written = event.written_or_whole(id.recurrence_id.as_deref());
    Some(InvitationNotice {
        id,
        title: event
            .occurrence_summary(&written)
            .filter(|title| !title.trim().is_empty()),
        changes: describe(event, &moved, display),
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
