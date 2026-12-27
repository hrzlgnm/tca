// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! What moved between two copies of an Event (issue #567): its times, its
//! LOCATION or how it repeats (issue #579), of the whole Event or of single
//! Occurrences. Also between a Series and the one its organizer Split off it.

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
    IcalRecurWeekday, NO_REPEAT, NO_RULE, Placed, When, civil_of, custom_repeat, describe_rule,
    drop_rule_end, has_recurrence_id, is_vevent, iso_of, iso_weekday, primary_mut, prop_line,
    remove_prop, rrule_until, weekday_of_iso, when_at,
};

/// How far from its identity an Override may have moved and still be found.
const OVERRIDE_REACH: SignedDuration = SignedDuration::from_hours(24 * 400);

const DAY: i64 = 86_400;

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

fn window_around(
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
            let weekday = weekday_of_iso(iso_weekday(start));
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
    fn in_order<T: Ord>(list: &mut Vec<T>) {
        list.sort_unstable();
        list.dedup();
    }
    in_order(&mut rule.by_second);
    in_order(&mut rule.by_minute);
    in_order(&mut rule.by_hour);
    in_order(&mut rule.by_month_day);
    in_order(&mut rule.by_year_day);
    in_order(&mut rule.by_week_no);
    in_order(&mut rule.by_month);
    in_order(&mut rule.by_set_pos);
    // The week's first day only counts when weeks are skipped or numbered.
    if rule.interval <= 1 && rule.by_week_no.is_empty() {
        rule.week_start = IcalRecurWeekday::Monday;
    }
    rule
}

/// How far `clock` is ahead of UTC at `at`.
fn offset_seconds(clock: &Clock, at: Timestamp, display: &TimeZone) -> i64 {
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
    /// `before` may be the Series this one was Split off from, under another
    /// UID: its Occurrence at the Split then stands for its times.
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
            before.spot_at_split(self, now.when, display)?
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
        // Single dates added to a one-off Event are no rule.
        let ruled = self.rules().chain(before.rules()).next().is_some();
        let rule = ruled && old != new && !self.same_rhythm(before, was, now, display);
        match self.shifted_clocks(before, now, display) {
            Some((from, to)) => Some((format!("{old}, {from}"), format!("{new}, {to}"))),
            None => rule.then_some((old, new)),
        }
    }

    /// The Primary's rules in words; `None` when there is only an Override.
    fn repeat_text(&self) -> Option<String> {
        let primary = self.primary().filter(|event| !has_recurrence_id(event))?;
        let start = civil_of(primary, "DTSTART")?;
        let rules: Vec<String> = self
            .rules()
            .map(|raw| match IcalRecurRule::parse(&raw) {
                Ok(rule) => describe_rule(&spelled_out(rule, start), None, None, false),
                Err(_) => custom_repeat(&raw),
            })
            .collect();
        Some(if rules.is_empty() {
            if self.is_series() { NO_RULE } else { NO_REPEAT }.into()
        } else {
            rules.join("; ")
        })
    }

    /// Whether both rules lead to the same starts from the first times
    /// compared on, or, at another time of day, to the same days. Too few
    /// Occurrences to tell counts as no. A Series of single dates has no
    /// rule: its dates must be the first ones the other leads to.
    fn same_rhythm(&self, before: &Self, was: When, now: When, display: &TimeZone) -> bool {
        let moved = start_of(was) != start_of(now);
        let listed = |event: &Self| event.is_series() && event.rules().next().is_none();
        let (was_listed, now_listed) = (listed(before), listed(self));
        let starts = |event: &Self, from: When| -> Option<Vec<i64>> {
            let rule = if was_listed || now_listed {
                event.endless_with_dates()?
            } else {
                event.endless()?
            };
            let clock = if moved {
                Some(event.clock_through(None).ok()?)
            } else {
                None
            };
            let window = window_around(start_of(from)?, SignedDuration::ZERO, RHYTHM_REACH)?;
            let placed = rule.placed(window, display);
            let starts = placed.iter().filter_map(|one| {
                let at = start_of(one.occurrence.when)?;
                Some(match (&clock, one.occurrence.when) {
                    (Some(clock), When::Timed { .. }) => {
                        (at.as_second() + offset_seconds(clock, at, display)).div_euclid(DAY)
                    }
                    (Some(_), When::AllDay { .. }) => at.as_second().div_euclid(DAY),
                    (None, _) => at.as_second(),
                })
            });
            Some(starts.collect())
        };
        match (starts(before, was), starts(self, now)) {
            (Some(old), Some(new)) => {
                // Their windows may end on either side of the last one.
                let told = old.len().min(new.len());
                let as_long = old.len().abs_diff(new.len()) <= 1
                    || (was_listed && told == old.len())
                    || (now_listed && told == new.len());
                told > 2 && as_long && old[..told] == new[..told]
            }
            _ => false,
        }
    }

    /// The names of both clocks, when they part at an Occurrence still ahead
    /// as this copy was written, by more than they already do at `first`. Two
    /// clocks of one name could not be told apart, and say nothing.
    fn shifted_clocks(
        &self,
        before: &Self,
        first: When,
        display: &TimeZone,
    ) -> Option<(String, String)> {
        if !self.is_series() || !before.is_series() || self.too_dense() {
            return None;
        }
        let first = start_of(first)?;
        let from = self.stamped().map_or(first, |stamp| stamp.max(first));
        let window = window_around(from, SignedDuration::ZERO, OVERRIDE_REACH)?;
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
        let apart = |at| offset_seconds(&old, at, display) - offset_seconds(&new, at, display);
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

    /// Where the Occurrence was that `tail`, the Series Split off this one,
    /// starts with at `when`. A Series shortened already ends right before
    /// it. In one not shortened yet, an Occurrence that starts right then
    /// has not moved, and any other is taken to have moved within its day,
    /// then its week, then the least.
    fn spot_at_split(&self, tail: &Self, when: When, display: &TimeZone) -> Option<Spot> {
        let spot = |when| Spot {
            when,
            location: self.place(""),
        };
        let at = start_of(when)?;
        let window = window_around(at, OVERRIDE_REACH, OVERRIDE_REACH)?;
        // Without a rule there is nothing to say where it was.
        let Some(rule) = self.endless().filter(|_| self.rules().next().is_some()) else {
            return Some(spot(when));
        };
        let starts = |event: &Self| -> Vec<(Timestamp, When)> {
            event
                .placed(window.clone(), display)
                .iter()
                .filter(|one| !one.occurrence.overridden)
                .filter_map(|one| Some((start_of(one.occurrence.when)?, one.occurrence.when)))
                .collect()
        };
        let (kept, all) = (starts(self), starts(&rule));
        // Its link to the tail says it was shortened: what it kept stayed.
        if self.siblings().iter().any(|uid| uid == tail.uid()) {
            let last_kept = kept.iter().map(|(start, _)| *start).max();
            let cut = match self.end_of_rule() {
                Some(end) if end == at => return Some(spot(when)),
                Some(end) => all.iter().find(|(start, _)| *start >= end),
                None => all
                    .iter()
                    .find(|(start, _)| last_kept.is_none_or(|last| *start > last)),
            };
            return Some(spot(cut.map_or(when, |(_, was)| *was)));
        }
        let exact = kept.iter().chain(&all).find(|(start, _)| *start == at);
        let nearest = || {
            // Days as the organizer's clock has them.
            let clock = self.clock_through(None).ok();
            let day = |(start, when): &(Timestamp, When)| {
                let ahead = match (&clock, when) {
                    (Some(clock), When::Timed { .. }) => offset_seconds(clock, *start, display),
                    _ => 0,
                };
                (start.as_second() + ahead).div_euclid(DAY)
            };
            // 1 January 1970 was a Thursday; weeks begin on Monday.
            let week = |day: i64| (day + 3).div_euclid(7);
            let here = day(&(at, when));
            all.iter().min_by_key(|one| {
                let there = day(one);
                (
                    there != here,
                    week(there) != week(here),
                    (one.0.as_second() - at.as_second()).abs(),
                )
            })
        };
        Some(match exact.or_else(nearest) {
            Some((_, was)) => spot(*was),
            None => spot(when),
        })
    }

    /// The first moment past the rule's UNTIL: where Nextcloud Splits a
    /// Series, it ends one second, or one day, before the Occurrence.
    fn end_of_rule(&self) -> Option<Timestamp> {
        self.rules()
            .filter_map(|raw| {
                if let Ok(until) = rrule_until(&raw) {
                    return until?.checked_add(SignedDuration::from_secs(1)).ok();
                }
                let until = IcalRecurRule::parse(&raw).ok()?.until?;
                if !self.is_all_day() {
                    return None;
                }
                let day = Date::new(
                    i16::try_from(until.year).ok()?,
                    i8::try_from(until.month).ok()?,
                    i8::try_from(until.day).ok()?,
                );
                let next = day.ok()?.tomorrow().ok()?;
                Some(next.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp())
            })
            .max()
    }

    /// Whether a rule repeats by the minute or faster: no meeting does, and
    /// following one without its end would take millions of steps.
    fn too_dense(&self) -> bool {
        self.rules()
            .filter_map(|raw| IcalRecurRule::parse(&raw).ok())
            .any(|rule| matches!(rule.freq, IcalRecurFreq::Secondly | IcalRecurFreq::Minutely))
    }

    /// The Primary's RRULE values, as written.
    fn rules(&self) -> impl Iterator<Item = String> {
        self.primary()
            .into_iter()
            .flat_map(|primary| &primary.items)
            .filter_map(|item| match item {
                IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case("RRULE") => {
                    Some(line.raw_value_str().to_string())
                }
                _ => None,
            })
    }

    /// The rule alone: no end, no Overrides, no single dates. `None` for one
    /// [`Self::too_dense`] to follow.
    fn endless(&self) -> Option<Self> {
        let mut rule = self.endless_with_dates()?;
        if let Some(primary) = primary_mut(&mut rule.cst) {
            remove_prop(primary, "RDATE");
            remove_prop(primary, "EXDATE");
        }
        Some(rule)
    }

    /// [`Self::endless`], but with the single dates added and excluded.
    fn endless_with_dates(&self) -> Option<Self> {
        if self.too_dense() {
            return None;
        }
        let mut rule = self.clone();
        rule.cst.items.retain(|item| {
            !matches!(item, IcalItem::Component(child)
                if is_vevent(child) && has_recurrence_id(child))
        });
        if let Some(primary) = primary_mut(&mut rule.cst) {
            drop_rule_end(primary);
        }
        Some(rule)
    }

    /// The Series the organizer's client says this one was Split off from, or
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

    /// Whether the organizer Split this Series off `old`. The link goes both
    /// ways, so only the later one was; and only its own organizer Splits a
    /// Series.
    pub(crate) fn split_off(&self, old: &Self) -> bool {
        let earlier = match (old.times(), self.times()) {
            (Some((old, _)), Some((new, _))) => old < new,
            _ => false,
        };
        earlier && old.is_series() && old.same_organizer(self)
    }

    fn same_organizer(&self, other: &Self) -> bool {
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

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use jiff::Timestamp;

    #[test]
    fn reach_reads_an_occurrence_date_and_refuses_a_bad_identity() {
        assert!(reach("20261214T100000Z").is_some());
        assert!(reach("20261214").is_some());
        assert!(reach("not-a-date").is_none());
        assert!(reach("").is_none());
        assert_eq!(
            reach("20261214T100000Z").unwrap().start,
            reach("20261214").unwrap().start
        );
    }

    #[test]
    fn clock_names_and_offsets_describe_the_clock() {
        let utc = Clock {
            zone: None,
            zones: vec![],
            utc: true,
            date: false,
            unresolved: false,
        };
        assert_eq!(clock_name(&utc), "UTC");
        let floating = Clock {
            zone: utc.zone.clone(),
            zones: vec![],
            utc: false,
            date: false,
            unresolved: false,
        };
        assert_eq!(clock_name(&floating), "local time");
        let at: Timestamp = "2026-12-14T10:00:00Z".parse().unwrap();
        assert_eq!(offset_seconds(&utc, at, &TimeZone::UTC), 0);
        assert_eq!(
            offset_seconds(&floating, at, &TimeZone::fixed(jiff::tz::offset(2))),
            7200
        );
    }
}
