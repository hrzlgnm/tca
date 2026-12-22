// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! An organizer's change to an Invitation's time or place (issue #567), told
//! in words: in the popover until the user dismisses it, and once as a
//! desktop notification when sync brings it in.

use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};
use serde::{Deserialize, Serialize};

use crate::{
    contract::{ApiError, OccurrenceId, display_zone, find_event},
    ical::{EventResource, Moved, When},
    store::{ArrivedChange, LocalEvent, Store},
};

/// How far ahead a Series' next Occurrence is looked for.
const NEXT_REACH: SignedDuration = SignedDuration::from_hours(24 * 400);

/// A value before and after a change, as shown.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OldNew {
    pub from: String,
    pub to: String,
}

/// A changed time or place of an Invitation, in the Display zone.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvitationChange {
    /// What changed: `Event`, `Series`, or one Occurrence by its date.
    pub subject: String,
    /// A Series' is its first Occurrence's.
    pub time: Option<OldNew>,
    pub location: Option<OldNew>,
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

/// `moved` as the popover lists it.
pub(crate) fn told(
    event: &EventResource,
    moved: &[Moved],
    display: &TimeZone,
) -> Vec<InvitationChange> {
    moved
        .iter()
        .map(|one| InvitationChange {
            subject: match one.recurrence_id.as_deref() {
                Some(identity) => format!("Occurrence of {}", identity_day(identity)),
                None if event.is_series() => "Series".into(),
                None => "Event".into(),
            },
            time: one.when.map(|(from, to)| OldNew {
                from: when_text(from, display),
                to: when_text(to, display),
            }),
            location: one.location.clone().map(|(from, to)| OldNew {
                from: from.unwrap_or_else(|| "no place".into()),
                to: to.unwrap_or_else(|| "no place".into()),
            }),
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
    if told(&local.event, &unseen(&local, &display), &display) == shown {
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
    for change in told(event, &moved, display) {
        let subject = if change.subject == "Event" {
            String::new()
        } else {
            format!("{}: ", change.subject)
        };
        if let Some(OldNew { from, to }) = change.time {
            lines.push(format!("{subject}New time: {to} (was {from})"));
        }
        if let Some(OldNew { from, to }) = change.location {
            lines.push(format!("{subject}New place: {to} (was {from})"));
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

fn identity_day(identity: &str) -> String {
    identity
        .get(..8)
        .and_then(|day| Date::strptime("%Y%m%d", day).ok())
        .map_or_else(|| identity.to_owned(), day_text)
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
