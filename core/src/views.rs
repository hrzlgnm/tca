// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The one path that builds what the UI sees: `OccurrenceView`s for reads
//! and for a mutation's optimistic delta, and `CalendarView`s for the
//! Calendar list. The contract keeps the DTOs; no second code path builds
//! a view.

use std::collections::{HashMap, HashSet};

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};

use crate::{
    account::account_addresses,
    attendees::{self, Inviter},
    contract::{
        ApiError, CalendarView, Moment, OccurrenceId, OccurrenceView, Partstat, SubscriptionView,
        ZonedTime, find_event,
    },
    ical::{Moved, Placed, When, reach},
    invitation_changes,
    store::{AccountId, CalendarId, LocalEvent, Store, StoredCalendar},
};

/// What the store knows around an Event: whose Calendar it is in.
pub(crate) struct Context {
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
}

/// An Event's flags, the same for each of its Occurrences.
pub(crate) struct Facts {
    series: bool,
    pub(crate) invitation: bool,
    /// See [`Context::unscheduled`].
    pub(crate) unscheduled: bool,
    read_only: bool,
    /// Its Calendar is Read-only or Disabled, so it can't be edited.
    calendar_read_only: bool,
    /// Its Calendar is Disabled (dormant).
    calendar_disabled: bool,
    /// The user's addresses in the Event's Calendar, for what differs per
    /// Occurrence.
    me: Vec<String>,
    /// Changes to its time, place or repeat the user has not dismissed.
    moved: Vec<Moved>,
}

impl Facts {
    /// Whether an undismissed change concerns the Occurrence `identity`
    /// names: its own, or its whole Series'.
    fn changed(&self, identity: Option<&str>) -> bool {
        self.moved.iter().any(|one| match &one.recurrence_id {
            None => self.series || identity.is_none(),
            own => own.as_deref() == identity,
        })
    }
}

impl Context {
    pub(crate) fn of(store: &Store) -> Result<Self, ApiError> {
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
        };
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

    pub(crate) fn me(&self, calendar: CalendarId) -> &[String] {
        self.me_by_calendar
            .get(&calendar.raw())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Who invites from `calendar`.
    pub(crate) fn inviter(&self, calendar: CalendarId) -> Inviter<'_> {
        Inviter {
            me: self.me(calendar),
            schedules: self.scheduling(calendar),
        }
    }

    /// The Calendar's name as the UI shows it.
    pub(crate) fn calendar_name(&self, calendar: CalendarId) -> String {
        self.calendar_names
            .get(&calendar.raw())
            .cloned()
            .unwrap_or_default()
    }

    /// Whether the Account behind `calendar` can deliver scheduling messages.
    pub(crate) fn scheduling(&self, calendar: CalendarId) -> bool {
        self.scheduling_calendars.contains(&calendar.raw())
    }

    /// Whether that server is known to write `SCHEDULE-STATUS` (`None`:
    /// not learned yet).
    pub(crate) fn status_written(&self, calendar: CalendarId) -> Option<bool> {
        self.status_written_by_calendar
            .get(&calendar.raw())
            .copied()
            .flatten()
    }

    /// Whether the Event is an Invitation: organized by someone else and
    /// naming attendees. Without an address to tell the user by, any
    /// organized Event with attendees counts as one.
    pub(crate) fn is_invitation(&self, local: &LocalEvent) -> bool {
        local.event.is_invitation(self.me(local.calendar))
    }

    /// Whether the user organizes the Event but its server delivers nothing:
    /// a change would silently leave the attendees with the old meeting, so
    /// it is read-only, apart from Reminders and its deletion.
    pub(crate) fn unscheduled(&self, local: &LocalEvent) -> bool {
        !self.scheduling(local.calendar) && local.event.organized_by_me(self.me(local.calendar))
    }

    pub(crate) fn facts(&self, local: &LocalEvent, display: &TimeZone) -> Facts {
        let me = self.me(local.calendar);
        let calendar_read_only = self.unwritable_calendars.contains(&local.calendar.raw());
        Facts {
            me: me.to_vec(),
            moved: invitation_changes::unseen(local, display),
            series: local.event.is_series(),
            invitation: self.is_invitation(local),
            unscheduled: self.unscheduled(local),
            read_only: local.event.organized_by_another(me)
                || self.unscheduled(local)
                || self.gone_calendars.contains(&local.calendar.raw())
                || calendar_read_only,
            calendar_read_only,
            calendar_disabled: self.disabled_calendars.contains(&local.calendar.raw()),
        }
    }
}

/// The Occurrence `id` names. Its identity bounds where to look; a one-off
/// Event has only one.
pub(crate) fn find_placed(
    local: &LocalEvent,
    id: &OccurrenceId,
    display: &TimeZone,
) -> Option<Placed> {
    let window = match id.recurrence_id.as_deref() {
        Some(identity) => reach(identity)?,
        // Every Occurrence of a Series has an identity; a one-off has a
        // single Occurrence, wherever get_calendar_range found it.
        None if local.event.is_series() => return None,
        None => Timestamp::MIN..Timestamp::MAX,
    };
    local
        .event
        .placed(window, display)
        .into_iter()
        .find(|one| one.recurrence_id == id.recurrence_id)
}

/// The Occurrences of `events` overlapping `window`, with the key they sort by.
pub(crate) fn expand_events(
    events: &[LocalEvent],
    context: &Context,
    window: &std::ops::Range<Timestamp>,
    display: &TimeZone,
) -> Vec<(Timestamp, OccurrenceView)> {
    let mut placed = Vec::new();
    for local in events {
        let facts = context.facts(local, display);
        for one in local.event.placed(window.clone(), display) {
            let at = sort_key(&one, display);
            placed.push((at, view(local, &one, &facts, display)));
        }
    }
    placed
}

/// The Occurrence `id` names as it now is, if it still shows.
pub(crate) fn upserted(
    store: &Store,
    context: &Context,
    id: &OccurrenceId,
    display: &TimeZone,
) -> Vec<OccurrenceView> {
    let Ok(local) = find_event(store, id) else {
        return vec![];
    };
    let facts = context.facts(&local, display);
    find_placed(&local, id, display)
        .map(|one| view(&local, &one, &facts, display))
        .into_iter()
        .collect()
}

/// Every Occurrence of `local` from the week containing `around` (an
/// instant) onward about a year, as replacement views: the optimistic delta for a Series
/// mutation whose Occurrence identities moved (an "all" shift, a
/// Split, a Calendar move) — the range reload still has the last word.
pub(crate) fn upserted_window(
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
    let facts = context.facts(local, display);
    local
        .event
        .placed(from..to, display)
        .iter()
        .map(|one| view(local, one, &facts, display))
        .collect()
}

/// `when` as the UI gets it: `written` is its wall clock in `zone`, else
/// the Display zone's.
pub(crate) fn moments(
    when: When,
    zone: Option<&str>,
    written: Option<(DateTime, DateTime)>,
    display: &TimeZone,
) -> (Moment, Moment) {
    match when {
        When::AllDay { start, end } => (
            Moment::Date(start.to_string()),
            Moment::Date(end.to_string()),
        ),
        When::Timed { start, end } => {
            let moment = |at: Timestamp, written: Option<DateTime>| {
                let local = written.unwrap_or_else(|| display.to_datetime(at));
                Moment::Timed(ZonedTime {
                    local: local.strftime("%Y-%m-%dT%H:%M:%S").to_string(),
                    zone_id: zone.map(ToOwned::to_owned),
                    instant_utc: at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
                })
            };
            (
                moment(start, written.map(|(start, _)| start)),
                moment(end, written.map(|(_, end)| end)),
            )
        }
    }
}

pub(crate) fn view(
    local: &LocalEvent,
    one: &Placed,
    facts: &Facts,
    display: &TimeZone,
) -> OccurrenceView {
    let all_day = matches!(one.occurrence.when, When::AllDay { .. });
    let (start, end) = moments(one.occurrence.when, one.zone.as_deref(), one.local, display);
    let written = local.event.written_or_whole(one.recurrence_id.as_deref());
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
        transparency: local.event.transparency(&written),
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
        unscheduled: facts.unscheduled,
        cancelled: local.event.occurrence_cancelled(&written),
        delivery_failed: attendees::delivery_failed(&local.event.people(&written), &facts.me)
            && !(facts.invitation && is_over(local, one, &written, display)),
        changed: facts.changed(one.recurrence_id.as_deref()),
        pending: local.pending,
        conflict: local.conflict,
    }
}

/// Whether everything that the answer on `one` speaks for is over: the
/// Occurrence itself, and the whole Series unless it has an answer of its own
/// (`written` names its Override). A server may no longer tell the organizer
/// then: Nextcloud sends no email for an Event that already took place.
pub(crate) fn is_over(local: &LocalEvent, one: &Placed, written: &str, display: &TimeZone) -> bool {
    let now = Timestamp::now();
    let ended = match one.occurrence.when {
        When::Timed { end, .. } => end <= now,
        When::AllDay { end, .. } => end <= now.to_zoned_datetime(display.clone()).date(),
    };
    if !ended || !local.event.is_series() || local.event.has_override(written) {
        return ended;
    }
    // Far enough for a Series that repeats every leap day.
    let horizon = now
        .checked_add(jiff::SignedDuration::from_hours(24 * 366 * 4))
        .unwrap_or(Timestamp::MAX);
    let own_answer = |later: &Placed| {
        let written = local.event.written_or_whole(later.recurrence_id.as_deref());
        local.event.has_override(&written)
    };
    local
        .event
        .placed(now..horizon, display)
        .iter()
        .all(own_answer)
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
    let written = local.event.written_or_whole(one.recurrence_id.as_deref());
    local
        .event
        .people(&written)
        .attendees
        .iter()
        .any(|attendee| {
            attendee.is_me(me) && partstat(attendee.partstat.as_deref()) == Partstat::Declined
        })
}

pub(crate) fn partstat(written: Option<&str>) -> Partstat {
    match written.map(str::to_ascii_uppercase).as_deref() {
        None | Some("NEEDS-ACTION") => Partstat::NeedsAction,
        Some("ACCEPTED") => Partstat::Accepted,
        Some("DECLINED") => Partstat::Declined,
        Some("TENTATIVE") => Partstat::Tentative,
        Some("DELEGATED") => Partstat::Delegated,
        Some(_) => Partstat::Unknown,
    }
}

/// A Calendar as the UI lists it.
pub(crate) fn calendar_view(calendar: StoredCalendar, context: &Context) -> CalendarView {
    CalendarView {
        schedules: context.scheduling(calendar.id),
        id: calendar.id.raw(),
        account_id: calendar.account.map(AccountId::raw),
        subscription: calendar
            .subscription
            .clone()
            .map(|subscription| SubscriptionView {
                url: subscription.url,
                kind: subscription.kind,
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
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::Date;

    use super::*;
    use crate::ical::EventResource;

    const SERIES: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:weekly@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\n\
DTEND:20261215T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=4\r\n\
SUMMARY:Weekly\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:weekly@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\n\
DTSTART:20261222T110000Z\r\n\
DTEND:20261222T120000Z\r\n\
SUMMARY:Weekly (moved)\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    const INVITE: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:invite@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=America/New_York:20261216T090000\r\n\
DTEND;TZID=America/New_York:20261216T100000\r\n\
SUMMARY:Planning\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    const ALL_DAY: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:allday@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART;VALUE=DATE:20261217\r\n\
DTEND;VALUE=DATE:20261218\r\n\
SUMMARY:Offsite\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    fn local(raw: &str) -> LocalEvent {
        LocalEvent {
            calendar: CalendarId::from_raw(1),
            href: "/dav/calendars/me/work/event.ics".into(),
            event: EventResource::parse(raw.as_bytes()).unwrap(),
            pending: false,
            conflict: false,
            last_seen: None,
        }
    }

    fn placed(raw: &str, display: &TimeZone) -> Vec<Placed> {
        local(raw)
            .event
            .placed(Timestamp::MIN..Timestamp::MAX, display)
    }

    fn id(uid: &str, recurrence_id: Option<&str>) -> OccurrenceId {
        OccurrenceId {
            calendar_id: 1,
            uid: uid.into(),
            recurrence_id: recurrence_id.map(str::to_owned),
        }
    }

    #[test]
    fn find_placed_bounds_a_series_by_its_identity() {
        let display = TimeZone::get("Europe/Berlin").unwrap();
        let series = local(SERIES);
        let found = find_placed(
            &series,
            &id("weekly@tca", Some("20261222T100000Z")),
            &display,
        );
        assert_eq!(
            found.unwrap().recurrence_id.as_deref(),
            Some("20261222T100000Z")
        );
        // An identity the Series no longer has must not reach its Primary.
        assert!(
            find_placed(
                &series,
                &id("weekly@tca", Some("20270101T100000Z")),
                &display
            )
            .is_none()
        );
    }

    #[test]
    fn find_placed_finds_a_one_off_anywhere() {
        let display = TimeZone::get("Europe/Berlin").unwrap();
        let one = local(ALL_DAY);
        assert!(find_placed(&one, &id("allday@tca", None), &display).is_some());
    }

    #[test]
    fn a_zone_is_foreign_by_its_clock_not_its_name() {
        let display = TimeZone::get("Europe/Berlin").unwrap();
        // A UTC Series was written on UTC, which is never foreign.
        assert!(!foreign(&placed(SERIES, &display)[0], &display));
        // New York wall clock is not Berlin's.
        assert!(foreign(&placed(INVITE, &display)[0], &display));
        // All-day Occurrences belong to no zone.
        assert!(!foreign(&placed(ALL_DAY, &display)[0], &display));
    }

    #[test]
    fn sort_key_places_an_all_day_occurrence_at_its_midnight() {
        let display = TimeZone::get("Europe/Berlin").unwrap();
        let expected = "2026-12-17"
            .parse::<Date>()
            .unwrap()
            .to_zoned_datetime(display.clone())
            .unwrap()
            .timestamp();
        assert_eq!(sort_key(&placed(ALL_DAY, &display)[0], &display), expected);
    }

    #[test]
    fn partstat_reads_the_written_answer_case_aside() {
        assert_eq!(partstat(None), Partstat::NeedsAction);
        assert_eq!(partstat(Some("needs-action")), Partstat::NeedsAction);
        assert_eq!(partstat(Some("DECLINED")), Partstat::Declined);
        assert_eq!(partstat(Some("something else")), Partstat::Unknown);
    }
}
