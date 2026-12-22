// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! What moved between two copies of an Event (issue #567): its times or its
//! LOCATION, of the whole Event or of single Occurrences.

use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
};

use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};

use super::{EventResource, Placed, When, has_recurrence_id, prop_line, timestamp};

/// How far from its identity an Override may have moved and still be found.
const OVERRIDE_REACH: SignedDuration = SignedDuration::from_hours(24 * 400);

/// A changed time or place, each as (before, now); at least one is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The Occurrence's identity, as [`Placed::recurrence_id`] gives it;
    /// `None` for the whole Event.
    pub recurrence_id: Option<String>,
    pub when: Option<(When, When)>,
    /// `None` on a side without a place.
    pub location: Option<(Option<String>, Option<String>)>,
}

/// Where and when the Event or one Occurrence is.
struct Spot {
    when: When,
    location: Option<String>,
}

impl Moved {
    fn between(recurrence_id: Option<String>, was: Spot, now: Spot) -> Option<Self> {
        let one = Self {
            recurrence_id,
            when: (was.when != now.when).then_some((was.when, now.when)),
            location: (was.location != now.location).then_some((was.location, now.location)),
        };
        (one.when.is_some() || one.location.is_some()).then_some(one)
    }
}

/// The instants an Occurrence with this identity may lie at.
pub(crate) fn reach(identity: &str) -> Option<Range<Timestamp>> {
    let day: Date = jiff::fmt::strtime::parse("%Y%m%d", identity.get(..8)?)
        .ok()?
        .to_date()
        .ok()?;
    let at = day.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp();
    Some(at.saturating_sub(OVERRIDE_REACH).ok()?..at.saturating_add(OVERRIDE_REACH).ok()?)
}

impl EventResource {
    /// What moved since `before`, an earlier copy: the whole Event first,
    /// then single Occurrences whose Override says otherwise than the whole.
    /// Compared by instant, so a copy the server only wrote differently has
    /// moved nothing. An Occurrence only one of the copies has, such as one
    /// a moved Series renamed or one called off, is not told apart.
    pub fn moved_since(&self, before: &Self, display: &TimeZone) -> Vec<Moved> {
        let whole = match (before.whole_spot(display), self.whole_spot(display)) {
            (Some(was), Some(now)) => Moved::between(None, was, now),
            _ => None,
        };
        let series_place = whole.as_ref().and_then(|whole| whole.location.clone());
        let mut found: Vec<Moved> = whole.into_iter().collect();

        let Some(window) = before
            .override_days()
            .chain(self.override_days())
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
        else {
            return found;
        };
        let was = before.identified(window.clone(), display);
        let now = self.identified(window, display);
        let overridden: BTreeSet<&String> = was
            .iter()
            .chain(&now)
            .filter(|(_, one)| one.occurrence.overridden)
            .map(|(identity, _)| identity)
            .collect();
        for identity in overridden {
            let (Some(old), Some(new)) = (was.get(identity), now.get(identity)) else {
                continue;
            };
            let moved = Moved::between(
                Some(identity.clone()),
                before.spot_of(old),
                self.spot_of(new),
            );
            let Some(mut moved) = moved else { continue };
            // It only follows its Series to the new place.
            if moved.location == series_place {
                moved.location = None;
            }
            if moved.when.is_some() || moved.location.is_some() {
                found.push(moved);
            }
        }
        found
    }

    /// The Primary's own times and place: a Series' first, not any
    /// Override's.
    fn whole_spot(&self, display: &TimeZone) -> Option<Spot> {
        self.primary()?;
        let (start, end) = self.times()?;
        let civil = |seconds| Some(TimeZone::UTC.to_datetime(timestamp(seconds)?));
        let when = if self.is_all_day() {
            When::AllDay {
                start: civil(start)?.date(),
                end: civil(end)?.date(),
            }
        } else if self.is_floating() {
            let place = |seconds| {
                display
                    .to_ambiguous_timestamp(civil(seconds)?)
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
        };
        Some(Spot {
            when,
            location: self.place(""),
        })
    }

    fn spot_of(&self, one: &Placed) -> Spot {
        Spot {
            when: one.occurrence.when,
            location: self.place(&self.written_or_whole(one.recurrence_id.as_deref())),
        }
    }

    /// The LOCATION worth telling: a blank one is none.
    fn place(&self, written: &str) -> Option<String> {
        self.location(written)
            .map(|place| place.trim().to_owned())
            .filter(|place| !place.is_empty())
    }

    /// Where each Override's Occurrence may lie.
    fn override_days(&self) -> impl Iterator<Item = Range<Timestamp>> {
        self.vevents()
            .filter(|event| has_recurrence_id(event))
            .filter_map(|event| reach(prop_line(event, "RECURRENCE-ID")?.raw_value_str().trim()))
    }

    fn identified(&self, window: Range<Timestamp>, display: &TimeZone) -> HashMap<String, Placed> {
        self.placed(window, display)
            .into_iter()
            .filter_map(|one| Some((one.recurrence_id.clone()?, one)))
            .collect()
    }
}
