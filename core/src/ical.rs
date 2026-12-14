// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The iCalendar seam (ADR 0003): the only code that sees the `ical-rs`
//! crate. Everything it exposes speaks tca's domain (Event, Series,
//! Override, Occurrence, Reminder), never crate types.
//!
//! A resource's raw bytes are canonical (ADR 0006); everything here is
//! derived from them, and an edit yields new bytes that differ from the old
//! only in the lines it touches.

use std::{fmt, ops::Range};

use ical::{
    alarm::IcalAlarms,
    component::{IcalComponent, IcalComponentKind, IcalComponentName},
    prop::{IcalPropKind, IcalPropName, recurrence_id::RECURRENCE_ID, summary::SUMMARY},
    recur::{
        IcalRecurDateTime,
        instant::{IcalRecurInstant, IcalRecurTimeline},
        set::IcalRecurOverride,
    },
    tree::{
        cst::{IcalCst, IcalItem},
        line::IcalLine,
    },
    tzdb,
    value::IcalValue,
};
use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};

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

/// An alert the user asked to receive at a set time before an Occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reminder {
    pub at: Timestamp,
    /// The summary of the Occurrence it is for.
    pub summary: String,
}

/// A change to an Event. Applied to a Series it changes the Series' own
/// properties: its Overrides keep theirs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    SetSummary(String),
}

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
            // RFC 4791 4.1: one master per resource, the rest Overrides.
            let masters = events(&cal.components)
                .filter(|event| !is_override(event))
                .count();
            if masters > 1 {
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

    /// The UID the master and every Override in the resource share.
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
        let mut placed: Vec<_> = timeline
            .expand(from.as_second(), until.as_second())
            .filter_map(|instant| {
                let when = when_of(&instant, display)?;
                let (start, end) = span(when, display)?;
                overlaps(start, end, &window).then(|| {
                    let occurrence = Occurrence {
                        when,
                        summary: summaries.summary(instant.over.then_some(instant.id)),
                        overridden: instant.over,
                    };
                    (start, occurrence)
                })
            })
            .collect();
        placed.sort_by_key(|(start, _)| *start);
        placed
            .into_iter()
            .map(|(_, occurrence)| occurrence)
            .collect()
    }

    /// The Reminders that fire inside `window`, in time order. Floating and
    /// All-day Occurrences count from their clock time in `display`, the
    /// Display zone.
    ///
    /// A Display zone without an IANA name (a bare offset) cannot be handed
    /// to the crate, so such Occurrences then count as if on UTC.
    pub fn reminders(&self, window: Range<Timestamp>, display: &TimeZone) -> Vec<Reminder> {
        let cal = self.cst.decode();
        let through = through_year(&window);
        let zones = tzdb::zones(&cal.components, through);
        let timeline = IcalRecurTimeline::of_uid(&cal.components, &self.uid, &zones);
        let summaries = Summaries::of(&cal.components, &timeline, &zones);
        let floating = display
            .iana_name()
            .and_then(|name| tzdb::zone(name, through));

        IcalAlarms::of_uid(&cal.components, &self.uid, &zones)
            .firings(
                window.start.as_second(),
                window.end.as_second(),
                floating.as_ref(),
            )
            .into_iter()
            .filter_map(|firing| {
                Some(Reminder {
                    at: timestamp(firing.instant)?,
                    summary: summaries.summary(firing.over),
                })
            })
            .collect()
    }
}

impl EventResource {
    /// Applies `edit`, changing only the lines it touches: every other byte
    /// stays as parsed.
    pub fn apply(&mut self, edit: Edit) {
        let event = self.master_mut();
        match edit {
            Edit::SetSummary(summary) => {
                if event.prop::<SUMMARY>().is_none() {
                    event.push_line(IcalLine::text("SUMMARY", ""));
                }
                event
                    .prop_mut::<SUMMARY>()
                    .expect("a SUMMARY, found or just added")
                    .set_text(summary);
            }
        }
    }

    /// The VEVENT an edit goes to: the one-off Event's or the Series' (the
    /// one without a RECURRENCE-ID), else the first Override, for a resource
    /// holding only Overrides, such as an Invitation to one Occurrence.
    fn master_mut(&mut self) -> &mut IcalCst<'static> {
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
    // The crate reads Floating and All-day times as if on UTC: their seconds
    // are a wall clock reading.
    let wall = |seconds: i64| Some(TimeZone::UTC.to_datetime(timestamp(seconds)?));
    Some(if instant.date {
        When::AllDay {
            start: wall(instant.start)?.date(),
            end: wall(instant.end)?.date(),
        }
    } else if instant.floating {
        let place = |seconds| {
            display
                .to_ambiguous_timestamp(wall(seconds)?)
                .compatible()
                .ok()
        };
        When::Timed {
            start: place(instant.start)?,
            end: place(instant.end)?,
        }
    } else {
        When::Timed {
            start: timestamp(instant.start)?,
            end: timestamp(instant.end)?,
        }
    })
}

/// The crate reaches the year 10000, one past jiff's range.
fn timestamp(seconds: i64) -> Option<Timestamp> {
    Timestamp::from_second(seconds).ok()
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
    use super::is_task_only;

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
}
