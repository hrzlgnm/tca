// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! What moved between two copies of an Event (issue #567): its times, its
//! LOCATION or how it repeats (issue #579), of the whole Event or of single
//! Occurrences. Also between a Series and the one its organizer cut off it.

use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
};

use ical::{
    recur::{IcalRecurMonth, IcalRecurWeekdayNum},
    tree::param::reltype::RELTYPE,
};
use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};

use super::{
    Clock, EventResource, IcalItem, IcalRecurDateTime, IcalRecurFreq, IcalRecurRule,
    IcalRecurWeekday, Placed, When, civil_of, describe_rule, drop_rule_end, has_recurrence_id,
    is_vevent, iso_of, iso_weekday, primary_mut, prop_line, remove_prop, when_at,
};

/// How far from its identity an Override may have moved and still be found.
const OVERRIDE_REACH: SignedDuration = SignedDuration::from_hours(24 * 400);

/// How far two repeats are followed to tell whether they are the same one.
const RHYTHM_REACH: SignedDuration = SignedDuration::from_hours(24 * 800);

/// A changed time, place or repeat, each as (before, now); at least one is
/// there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The Occurrence's identity, as [`Placed::recurrence_id`] gives it;
    /// `None` for the whole Event.
    pub recurrence_id: Option<String>,
    /// When it was before.
    pub before: When,
    pub when: Option<(When, When)>,
    /// `None` on a side without a place.
    pub location: Option<(Option<String>, Option<String>)>,
    /// How the whole Event repeats, in words, without its end.
    pub repeat: Option<(String, String)>,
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
            before: was.when,
            when: (was.when != now.when).then_some((was.when, now.when)),
            location: (was.location != now.location).then_some((was.location, now.location)),
            repeat: None,
        };
        one.any().then_some(one)
    }

    fn any(&self) -> bool {
        self.when.is_some() || self.location.is_some() || self.repeat.is_some()
    }
}

/// The start as one number; an All-day one's is its date on UTC.
fn start_of(when: When) -> Option<Timestamp> {
    match when {
        When::Timed { start, .. } => Some(start),
        When::AllDay { start, .. } => {
            Some(start.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp())
        }
    }
}

fn around(
    at: Timestamp,
    before: SignedDuration,
    after: SignedDuration,
) -> Option<Range<Timestamp>> {
    Some(at.saturating_sub(before).ok()?..at.saturating_add(after).ok()?)
}

/// `rule` without its end and with the day its start implies written out, so
/// a rule that names it and one that leaves it out read the same.
fn spelled_out(mut rule: IcalRecurRule, start: IcalRecurDateTime) -> IcalRecurRule {
    rule.until = None;
    rule.count = None;
    let no_day =
        rule.by_day.is_empty() && rule.by_month_day.is_empty() && rule.by_year_day.is_empty();
    match rule.freq {
        IcalRecurFreq::Weekly if no_day => {
            let weekday = [
                IcalRecurWeekday::Monday,
                IcalRecurWeekday::Tuesday,
                IcalRecurWeekday::Wednesday,
                IcalRecurWeekday::Thursday,
                IcalRecurWeekday::Friday,
                IcalRecurWeekday::Saturday,
                IcalRecurWeekday::Sunday,
            ][usize::from(iso_weekday(start) - 1)];
            rule.by_day.push(IcalRecurWeekdayNum {
                ordinal: None,
                weekday,
            });
        }
        IcalRecurFreq::Monthly if no_day => rule.by_month_day.push(start.day as i8),
        IcalRecurFreq::Yearly if no_day && rule.by_week_no.is_empty() => {
            rule.by_month_day.push(start.day as i8);
            if rule.by_month.is_empty() {
                rule.by_month.push(IcalRecurMonth {
                    number: start.month,
                    leap: false,
                });
            }
        }
        _ => {}
    }
    rule.by_day
        .sort_by_key(|day| (iso_of(day.weekday), day.ordinal));
    rule.by_day.dedup();
    // The week's first day only counts when weeks are skipped or numbered.
    if rule.interval <= 1 && rule.by_week_no.is_empty() {
        rule.week_start = IcalRecurWeekday::Monday;
    }
    rule
}

/// How far `clock` is ahead of UTC at `at`, in seconds.
fn offset(clock: &Clock, at: Timestamp, display: &TimeZone) -> i64 {
    match &clock.zone {
        Some(zone) => zone.local(at.as_second()).seconds() - at.as_second(),
        None if clock.utc => 0,
        None => i64::from(display.to_offset(at).seconds()),
    }
}

/// A clock as people call it: `New York time` for `America/New_York`.
fn clock_name(clock: &Clock) -> String {
    let Some(zone) = &clock.zone else {
        return if clock.utc { "UTC" } else { "local time" }.into();
    };
    let city = zone.id.rsplit('/').next().unwrap_or(&zone.id);
    let city = city.replace('_', " ");
    if city.to_ascii_lowercase().ends_with("time") || city.eq_ignore_ascii_case("utc") {
        city
    } else {
        format!("{city} time")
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
    /// Whether anything moved since `before` in some Display zone. Only a
    /// change between Floating and zoned time depends on the zone, and two
    /// zones that never agree can't both miss that.
    pub(crate) fn may_have_moved_since(&self, before: &Self) -> bool {
        [TimeZone::UTC, TimeZone::fixed(jiff::tz::offset(1))]
            .iter()
            .any(|zone| !self.moved_since(before, zone).is_empty())
    }

    /// What moved since `before`, an earlier copy: the whole Event first,
    /// then single Occurrences whose Override says otherwise than the whole.
    /// Compared by instant, so a copy the server only wrote differently has
    /// moved nothing. An Occurrence only one of the copies has, such as one
    /// a moved Series renamed or one called off, is not told apart.
    ///
    /// `before` may be the Series this one was cut off from, under another
    /// UID: its slot next to this one's start then stands for its times.
    pub fn moved_since(&self, before: &Self, display: &TimeZone) -> Vec<Moved> {
        let whole = self.whole_moved_since(before, display);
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
            if moved.any() {
                found.push(moved);
            }
        }
        found
    }

    fn whole_moved_since(&self, before: &Self, display: &TimeZone) -> Option<Moved> {
        let now = self.whole_spot(display)?;
        let was = if self.uid() == before.uid() {
            before.whole_spot(display)?
        } else {
            before.slot_near(now.when, display)?
        };
        let mut moved = Moved {
            recurrence_id: None,
            before: was.when,
            when: None,
            location: None,
            repeat: self.repeat_since(before, was.when, now.when, display),
        };
        if let Some(between) = Moved::between(None, was, now) {
            moved.when = between.when;
            moved.location = between.location;
        }
        moved.any().then_some(moved)
    }

    /// How the repeat changed, given the first times compared: another rule,
    /// or the same one on a clock that takes an Occurrence elsewhere. Where
    /// it ends, and single dates added or excluded, are no part of it.
    fn repeat_since(
        &self,
        before: &Self,
        was: When,
        now: When,
        display: &TimeZone,
    ) -> Option<(String, String)> {
        let (old, new) = (before.repeat_text()?, self.repeat_text()?);
        // One rule can be written in many ways: where it leads decides.
        let rule = old != new && (was != now || !self.same_rhythm(before, now, display));
        match self.shifted_clocks(before, now, display) {
            Some((from, to)) => Some((format!("{old}, {from}"), format!("{new}, {to}"))),
            None => rule.then_some((old, new)),
        }
    }

    /// The Primary's rules in words; `None` when there is only an Override.
    fn repeat_text(&self) -> Option<String> {
        let primary = self.primary().filter(|event| !has_recurrence_id(event))?;
        let start = civil_of(primary, "DTSTART")?;
        let rules: Vec<String> = primary
            .items
            .iter()
            .filter_map(|item| match item {
                IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case("RRULE") => {
                    let raw = line.raw_value_str();
                    Some(match IcalRecurRule::parse(&raw) {
                        Ok(rule) => describe_rule(&spelled_out(rule, start), None, None, false),
                        Err(_) => format!("Custom repeat ({raw})"),
                    })
                }
                _ => None,
            })
            .collect();
        Some(if rules.is_empty() {
            "Does not repeat".into()
        } else {
            rules.join("; ")
        })
    }

    /// Whether both rules lead to the same starts from `from` on. Too few of
    /// them to tell counts as no.
    fn same_rhythm(&self, before: &Self, from: When, display: &TimeZone) -> bool {
        let Some(window) =
            start_of(from).and_then(|at| around(at, SignedDuration::ZERO, RHYTHM_REACH))
        else {
            return false;
        };
        let starts = |event: &Self| -> Vec<Timestamp> {
            event
                .endless()
                .placed(window.clone(), display)
                .iter()
                .filter_map(|one| start_of(one.occurrence.when))
                .collect()
        };
        let mine = starts(self);
        mine.len() > 2 && mine == starts(before)
    }

    /// The names of both clocks, when they part at an Occurrence still ahead
    /// as this copy was written, by more than they already do at `first`. Two clocks of one name
    /// could not be told apart, and say nothing.
    fn shifted_clocks(
        &self,
        before: &Self,
        first: When,
        display: &TimeZone,
    ) -> Option<(String, String)> {
        if !self.is_series() || !before.is_series() {
            return None;
        }
        let first = start_of(first)?;
        let from = self.stamped().map_or(first, |stamp| stamp.max(first));
        let window = around(from, SignedDuration::ZERO, OVERRIDE_REACH)?;
        let year = Some(i32::from(display.to_datetime(window.end).year()));
        let (old, new) = (
            before.clock_through(year).ok()?,
            self.clock_through(year).ok()?,
        );
        if old.date || new.date || old.unresolved || new.unresolved {
            return None;
        }
        let names = (clock_name(&old), clock_name(&new));
        if names.0 == names.1 {
            return None;
        }
        let apart = |at| offset(&old, at, display) - offset(&new, at, display);
        self.placed(window, display)
            .iter()
            .filter(|one| !one.occurrence.overridden)
            .filter_map(|one| start_of(one.occurrence.when))
            .any(|at| apart(at) != apart(first))
            .then_some(names)
    }

    /// When the organizer wrote this copy (DTSTAMP).
    fn stamped(&self) -> Option<Timestamp> {
        let raw = prop_line(self.primary()?, "DTSTAMP")?.raw_value_str();
        let civil = jiff::civil::DateTime::strptime("%Y%m%dT%H%M%SZ", raw.trim()).ok()?;
        Some(civil.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp())
    }

    /// The Series' own slot nearest to `when`, wherever it ends by now.
    fn slot_near(&self, when: When, display: &TimeZone) -> Option<Spot> {
        let at = start_of(when)?;
        let slot = self
            .endless()
            .placed(around(at, OVERRIDE_REACH, OVERRIDE_REACH)?, display)
            .into_iter()
            .filter_map(|one| Some((start_of(one.occurrence.when)?, one.occurrence.when)))
            .min_by_key(|(start, _)| (start.as_second() - at.as_second()).abs());
        match slot {
            Some((_, when)) => Some(Spot {
                when,
                location: self.place(""),
            }),
            None => self.whole_spot(display),
        }
    }

    /// The rule alone: no end, no Overrides, no single dates.
    fn endless(&self) -> Self {
        let mut rule = self.clone();
        rule.cst.items.retain(|item| {
            !matches!(item, IcalItem::Component(child)
                if is_vevent(child) && has_recurrence_id(child))
        });
        if let Some(primary) = primary_mut(&mut rule.cst) {
            remove_prop(primary, "RDATE");
            remove_prop(primary, "EXDATE");
            drop_rule_end(primary);
        }
        rule
    }

    /// The Series the organizer's client says this one was cut off from, or
    /// the other way round: Nextcloud links both to each other.
    pub(crate) fn siblings(&self) -> Vec<String> {
        let Some(primary) = self.primary() else {
            return Vec::new();
        };
        primary
            .items
            .iter()
            .filter_map(|item| match item {
                IcalItem::Prop(line)
                    if line.name.get().eq_ignore_ascii_case("RELATED-TO")
                        && line
                            .param::<RELTYPE>()
                            .is_some_and(|kind| kind.eq_ignore_ascii_case("SIBLING")) =>
                {
                    Some(line.raw_value_str().trim().to_owned())
                }
                _ => None,
            })
            .collect()
    }

    pub(crate) fn same_organizer(&self, other: &Self) -> bool {
        match (self.people("").organizer, other.people("").organizer) {
            (Some(one), Some(two)) => two.is_me(&[one.address().to_owned()]),
            _ => false,
        }
    }

    /// The Primary's own times and place: a Series' first, not any
    /// Override's.
    fn whole_spot(&self, display: &TimeZone) -> Option<Spot> {
        self.primary()?;
        let when = when_at(
            self.times()?,
            self.is_all_day(),
            self.is_floating(),
            display,
        )?;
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
