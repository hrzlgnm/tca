// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Event editing (#431): the update behind `contract::update_event`. It
//! validates the asked edit, tries it on a copy, queues the Pending intent
//! and answers the optimistic delta. The contract keeps the DTOs and the
//! command entry function; views are built by [`crate::views`].

use jiff::{Timestamp, tz::TimeZone};

use crate::{
    api::display_zone,
    attendees::{self, AttendeesEdit, Inviter},
    contract::{
        ApiError, EventFields, MutationResult, OccurrenceId, OccurrenceView, Scope, TimeEdit,
        Write, card_scope, changes_of, editable, find_event, free_href_in, fresh_name,
        pending_error, whole, writable,
    },
    history::ActionKind,
    ical::{
        Changes, Edit, EditError, EventResource, Kind, RecurrenceChange, RecurrenceProblem, When,
    },
    pending,
    store::{CalendarId, LocalEvent, Store},
    undo, views,
};

/// The update `contract::update_event` runs: changes an Event's fields at
/// the asked scope, or moves it to another Calendar of the same Account.
pub fn update(
    store: &mut Store,
    id: &OccurrenceId,
    fields: &EventFields,
    scope: Scope,
    zone: &str,
) -> Result<MutationResult, ApiError> {
    let display = display_zone(zone)?;
    let moving_to = fields
        .calendar_id
        .filter(|calendar_id| *calendar_id != id.calendar_id);
    validate(fields, scope, moving_to.is_some())?;
    let context = views::Context::of(store)?;
    let local = editable(
        store,
        &context,
        id,
        scope,
        if only_reminders(fields) {
            Write::Reminders
        } else {
            Write::Fields
        },
    )?;
    // The server sees a move as a cancellation and a new Event, and would
    // tell the attendees so (ADR 0024).
    let invites = |edit: &AttendeesEdit| !edit.after.is_empty();
    if moving_to.is_some()
        && (local.event.organizer_with_attendees()
            || fields.attendees.as_ref().is_some_and(invites))
    {
        return Err(ApiError::validation(
            "a Meeting can't move to another Calendar: its attendees would be told it is cancelled",
        ));
    }
    // A Calendar move is whole-Event: its scope is never narrowed.
    let scope = if moving_to.is_none() {
        card_scope(&local, id, scope, context.is_invitation(&local))
    } else {
        scope
    };
    let inviter = context.inviter(local.calendar);
    let plan = plan(
        &local,
        id,
        fields,
        scope,
        &display,
        moving_to.is_some(),
        &inviter,
    )?;
    if moving_to.is_none() {
        preflight(&local, scope, &plan)?;
    }
    // Every fallible read before the write: once the intent is queued,
    // the caller must get its change id back.
    if let Some(target_calendar_id) = moving_to {
        return move_event(
            store,
            &context,
            &local,
            id,
            target_calendar_id,
            &plan.changes,
            &display,
            plan.around,
        );
    }
    let tail = queue(store, &local, scope, &plan)?;
    attendees::remember_invited(store, local.calendar, &plan.changes.attendees);
    let (removed, upserted) = delta(
        store, &context, &local, id, &display, fields, scope, &plan, &tail,
    );
    Ok(MutationResult {
        upserted,
        removed,
        undo: None,
    })
}

/// Refuses an ask that cannot mean anything, before the store is read.
fn validate(fields: &EventFields, scope: Scope, moving: bool) -> Result<(), ApiError> {
    if moving && scope != Scope::All {
        return Err(ApiError::validation(
            "moving to another Calendar moves the whole Event, all its Occurrences",
        ));
    }
    if no_field_change(fields) && fields.reminders.is_none() && !moving {
        return Err(ApiError::validation("the edit changes nothing"));
    }
    if let Some(change) = &fields.recurrence {
        // A rule belongs to the Series, never to one Occurrence: there is
        // no "this one" to write it on.
        if scope == Scope::ThisOne {
            return Err(ApiError::validation(
                EditError::RecurrenceOnOccurrence.to_string(),
            ));
        }
        if let RecurrenceChange::Set { rule } = change
            && let Some(problem) = rule.problem()
        {
            return Err(problem.into());
        }
    }
    Ok(())
}

/// Whether `fields` sets the Reminders and nothing else.
fn only_reminders(fields: &EventFields) -> bool {
    no_field_change(fields) && fields.calendar_id.is_none() && fields.reminders.is_some()
}

/// What one edit resolved to on the stored Event: the seam changes, the
/// identity it reaches, and where the optimistic delta expands a changed
/// Series.
#[derive(Debug)]
struct Plan {
    changes: Changes,
    recurrence_id: String,
    /// An Occurrence start near which the delta reads a changed Series.
    around: i64,
}

/// Reads the asked fields into the plan: the kind switch, the times (kept at
/// their instant where they were only shown back), and the recurrence guard.
fn plan(
    local: &LocalEvent,
    id: &OccurrenceId,
    fields: &EventFields,
    scope: Scope,
    display: &TimeZone,
    moving: bool,
    inviter: &Inviter<'_>,
) -> Result<Plan, ApiError> {
    let was_all_day = local.event.is_all_day();
    let all_day = fields.all_day.unwrap_or(was_all_day);
    let switching = all_day != was_all_day;
    if switching {
        if local.event.is_series() {
            return Err(ApiError::validation(
                EditError::SeriesKindChange.to_string(),
            ));
        }
        if fields.start.is_none() || fields.end.is_none() {
            return Err(ApiError::validation(
                "switching between timed and All-day needs a new start and end",
            ));
        }
    }
    // Floating time belongs to no zone: the wall clock told is the one
    // written, whichever zone the user is in (the seam reads a floating
    // value as that wall clock on UTC). An Event switched to timed gets
    // the Display zone, as a new one does.
    let clock = if all_day || (!switching && local.event.is_floating()) {
        TimeZone::UTC
    } else {
        display.clone()
    };
    let mut changes = changes_of(fields, &clock, all_day)?;
    if switching {
        changes.kind = Some(if all_day {
            Kind::AllDay
        } else {
            Kind::Timed(display.iana_name().map(str::to_owned).ok_or_else(|| {
                ApiError::validation("the Display zone has no IANA name to write")
            })?)
        });
    }
    if let Some(edit) = &fields.attendees {
        // One resource has one organizer: a component that names none takes
        // the one the others name, and another's name there refuses the
        // Invitation.
        let organizers = local.event.organizers();
        let named = organizers
            .iter()
            .find(|one| !one.is_me(inviter.me))
            .or(organizers.first());
        (changes.organizer, changes.attendees) = attendees::edits(edit, named, inviter)?;
    }
    if !moving && changes == Changes::default() {
        return Err(ApiError::validation("the edit changes nothing"));
    }
    // A time sent back as it shows keeps the instant it has: in a
    // fall-back's repeated hour the wall clock alone names the first pass,
    // and resizing only the end must not move the start. Which "was"
    // depends on the scope: the Primary's for "all" (an Occurrence's told
    // times converted by the same shift), the Occurrence's own for the
    // other two.
    let occurrence_times =
        views::find_placed(local, id, &clock).and_then(|placed| match placed.occurrence.when {
            When::Timed { start, end } => Some((start.as_second(), end.as_second())),
            When::AllDay { start, end } => Some((
                start
                    .to_zoned_datetime(TimeZone::UTC)
                    .ok()?
                    .timestamp()
                    .as_second(),
                end.to_zoned_datetime(TimeZone::UTC)
                    .ok()?
                    .timestamp()
                    .as_second(),
            )),
        });
    // A switch of kind writes the told times as they are: the old ones
    // are of the other kind, so there is no instant to keep.
    if let Some((start, end)) = changes.times.filter(|_| !switching) {
        match scope {
            Scope::All if local.event.is_series() && id.recurrence_id.is_some() => {
                let was = occurrence_times.ok_or_else(|| {
                    ApiError::validation("that Occurrence's times can't be rewritten")
                })?;
                let (primary_start, primary_end) = local.event.times().ok_or_else(|| {
                    ApiError::validation("that Occurrence's times can't be rewritten")
                })?;
                let (start, end) = adjusted_times(fields, (start, end), was, &clock)?;
                // The selected occurrence's duration change — not
                // its duration — applies to the Primary: dragging a
                // shorter Override must not shrink every ordinary
                // occurrence, and must never invert the Primary.
                let derived_end = primary_end + (start - was.0) + ((end - start) - (was.1 - was.0));
                let derived_start = primary_start + (start - was.0);
                if derived_end <= derived_start {
                    return Err(ApiError::validation(
                        "that resize would invert the Series itself",
                    ));
                }
                changes.times = Some((derived_start, derived_end));
            }
            Scope::All => {
                if let Some(was) = local.event.times() {
                    changes.times = Some(adjusted_times(fields, (start, end), was, &clock)?);
                }
            }
            Scope::ThisOne | Scope::ThisAndFollowing => {
                if let Some(was) = occurrence_times {
                    changes.times = Some(adjusted_times(fields, (start, end), was, &clock)?);
                }
            }
        }
    }
    Ok(Plan {
        changes,
        recurrence_id: id.recurrence_id.clone().unwrap_or_default(),
        around: occurrence_times
            .map(|(start, _)| start)
            .or_else(|| local.event.times().map(|(start, _)| start))
            .unwrap_or(0),
    })
}

/// An edit the Event refuses, as the user is told: a repeat that can't start
/// where the edit puts it names its field, like any other repeat problem.
fn refused(err: EditError) -> ApiError {
    match err {
        EditError::WorkdaysFromWeekend => RecurrenceProblem::WeekendStart.into(),
        err => ApiError::validation(err.to_string()),
    }
}

/// Tries the edit on a copy first: an edit that can't apply is refused
/// before anything is queued.
fn preflight(local: &LocalEvent, scope: Scope, plan: &Plan) -> Result<(), ApiError> {
    match scope {
        Scope::All => local
            .event
            .clone()
            .try_apply(&Edit::Update(plan.changes.clone()))
            .map_err(refused),
        Scope::ThisOne => local
            .event
            .clone()
            .try_apply(&Edit::Occurrence {
                recurrence_id: plan.recurrence_id.clone(),
                changes: plan.changes.clone(),
            })
            .map_err(refused),
        Scope::ThisAndFollowing => {
            let probe = local.event.clone();
            let tail = probe
                .split_tail(&plan.recurrence_id, &format!("{}@tca", fresh_name()))
                .map_err(|err| ApiError::validation(err.to_string()))?;
            if plan.changes != Changes::default() {
                let mut tail = EventResource::parse(&tail)
                    .map_err(|err| ApiError::validation(err.to_string()))?;
                // The same tail edit queueing makes, so an extra-date cut
                // is reanchored here exactly as it will be there.
                probe
                    .retime_tail(&mut tail, &plan.recurrence_id, &plan.changes)
                    .map_err(refused)?;
            }
            Ok(())
        }
    }
}

/// Queues the Pending intent. Answers a Split's new tail (href, UID).
fn queue(
    store: &mut Store,
    local: &LocalEvent,
    scope: Scope,
    plan: &Plan,
) -> Result<Option<(String, String)>, ApiError> {
    let target = whole(local);
    let mut tail = None;
    let change = match scope {
        Scope::All => pending::queue_edit(store, &target, plan.changes.clone()),
        Scope::ThisOne => {
            pending::queue_override(store, &target, &plan.recurrence_id, plan.changes.clone())
        }
        Scope::ThisAndFollowing => {
            let tail_href = tail_href_for(store, local)?;
            let uid = format!("{}@tca", fresh_name());
            let queued = pending::queue_split(
                store,
                &target,
                &plan.recurrence_id,
                &uid,
                &tail_href,
                Some(plan.changes.clone()),
            );
            if queued.is_ok() {
                tail = Some((tail_href, uid));
            }
            queued
        }
    }
    .map_err(pending_error)?;
    match &tail {
        Some((_, uid)) => undo::split(store, local, uid, change),
        None => undo::changed(store, ActionKind::Edit, local, change),
    }
    Ok(tail)
}

/// The optimistic delta: after a Series shift or a Split the old
/// Occurrence identities are gone, so the whole old Series leaves and the
/// resulting Occurrences come back as replacements (the announced range
/// reload has the last word either way).
#[allow(clippy::too_many_arguments)]
fn delta(
    store: &Store,
    context: &views::Context,
    local: &LocalEvent,
    id: &OccurrenceId,
    display: &TimeZone,
    fields: &EventFields,
    scope: Scope,
    plan: &Plan,
    tail: &Option<(String, String)>,
) -> (Vec<OccurrenceId>, Vec<OccurrenceView>) {
    let whole_id = OccurrenceId {
        calendar_id: id.calendar_id,
        uid: id.uid.clone(),
        recurrence_id: None,
    };
    match scope {
        Scope::ThisAndFollowing => {
            let mut delta = find_event(store, id)
                .map(|head| views::upserted_window(context, &head, display, plan.around))
                .unwrap_or_default();
            if let Some((_, tail_uid)) = tail
                && let Ok(tail_local) = find_event(
                    store,
                    &OccurrenceId {
                        calendar_id: id.calendar_id,
                        uid: tail_uid.clone(),
                        recurrence_id: None,
                    },
                )
            {
                delta.extend(views::upserted_window(
                    context,
                    &tail_local,
                    display,
                    plan.around,
                ));
            }
            (vec![whole_id], delta)
        }
        // A repeat change moves the Series' identities (or makes one), as an
        // "all" time shift does: the whole old Series leaves and the new
        // window comes back.
        Scope::All
            if fields.recurrence.is_some()
                || (local.event.is_series() && id.recurrence_id.is_some()) =>
        {
            (
                vec![whole_id],
                find_event(store, id)
                    .map(|fresh| views::upserted_window(context, &fresh, display, plan.around))
                    .unwrap_or_default(),
            )
        }
        _ => (vec![], views::upserted(store, context, id, display)),
    }
}

/// Whether `fields` sets none of the Event's own fields. The Reminders and a
/// Calendar move are decided separately: they are what may be the only ask.
fn no_field_change(fields: &EventFields) -> bool {
    fields.title.is_none()
        && fields.location.is_none()
        && fields.description.is_none()
        && fields.categories.is_none()
        && fields.class.is_none()
        && fields.transparency.is_none()
        && fields.start.is_none()
        && fields.end.is_none()
        && fields.all_day.is_none()
        && fields.recurrence.is_none()
        && fields.attendees.is_none()
}

/// The told start/end with any time shown as it was kept at its instant
/// (see `shown_as`), refused where the end reads before the start.
fn adjusted_times(
    fields: &EventFields,
    told: (i64, i64),
    was: (i64, i64),
    clock: &TimeZone,
) -> Result<(i64, i64), ApiError> {
    let start = if shown_as(&fields.start, was.0, clock) {
        was.0
    } else {
        told.0
    };
    let end = if shown_as(&fields.end, was.1, clock) {
        was.1
    } else {
        told.1
    };
    if end <= start {
        return Err(ApiError::validation("an Event must end after it starts"));
    }
    Ok((start, end))
}

/// Whether `told` is the wall clock `was` shows on `clock`.
fn shown_as(told: &Option<TimeEdit>, was: i64, clock: &TimeZone) -> bool {
    match told {
        Some(TimeEdit::Zoned(exact)) => exact
            .instant_utc
            .parse::<Timestamp>()
            .is_ok_and(|at| at.as_second() == was),
        Some(TimeEdit::Wall(text)) => {
            let shown = Timestamp::from_second(was).ok().map(|at| {
                at.to_zoned_datetime(clock.clone())
                    .strftime("%Y-%m-%dT%H:%M")
                    .to_string()
            });
            Some(text.as_str()) == shown.as_deref()
        }
        None => false,
    }
}

/// The href a fresh Series tail gets in `local`'s Calendar: the Event's
/// own name with a counter until it is free, as a create's would be.
fn tail_href_for(store: &Store, local: &LocalEvent) -> Result<String, ApiError> {
    let calendar = store
        .calendar(local.calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    let base = local
        .href
        .rsplit('/')
        .next()
        .unwrap_or("event")
        .trim_end_matches(".ics");
    for n in 1..1000 {
        let name = if n == 1 {
            format!("{base}-2")
        } else {
            format!("{base}-{n}")
        };
        let href = format!("{}/{name}.ics", calendar.href.trim_end_matches('/'));
        if store.server_copy(local.calendar, &href)?.is_none() {
            return Ok(href);
        }
    }
    Err(ApiError::validation(
        "no free name for the new Series in this Calendar",
    ))
}

/// Moves the whole Event `local` (with `changes` applied) to another
/// Calendar of the same Account and queues the move as one change.
#[allow(clippy::too_many_arguments)]
fn move_event(
    store: &mut Store,
    context: &views::Context,
    local: &LocalEvent,
    id: &OccurrenceId,
    target_calendar_id: i64,
    changes: &Changes,
    display: &TimeZone,
    around: i64,
) -> Result<MutationResult, ApiError> {
    let target_calendar = CalendarId::from_raw(target_calendar_id);
    let target = store
        .calendar(target_calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    writable(&target)?;
    let source = store
        .calendar(local.calendar)?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    if target.account != source.account {
        return Err(ApiError::validation(
            "moving to another Calendar works within the same Account",
        ));
    }
    let file = local.href.rsplit('/').next().unwrap_or("event.ics");
    let base = file.trim_end_matches(".ics");
    let preferred_href = format!("{}/{}", target.href.trim_end_matches('/'), file);
    let target_href = match store.server_copy(target_calendar, &preferred_href)? {
        None => preferred_href,
        // A tombstone is not a live Event: an earlier move (moving back)
        // or delete still owns that href until it settles, so take the
        // next free name instead of refusing the move.
        Some(copy) if copy.deleted => free_href_in(store, target_calendar, base)?,
        Some(_) => {
            return Err(ApiError::validation(
                "that Calendar already has an Event with this name",
            ));
        }
    };
    if store.local_event(target_calendar, &id.uid)?.is_some() {
        return Err(ApiError::validation("that Calendar already has this Event"));
    }
    let pre_raw = local.event.to_bytes();
    let mut moved = local.event.clone();
    moved
        .try_apply(&Edit::Update(changes.clone()))
        .map_err(refused)?;
    let change = pending::queue_move(
        store,
        &whole(local),
        target_calendar,
        &target_href,
        &moved.to_bytes(),
        &pre_raw,
        Some(changes.clone()),
    )
    .map_err(pending_error)?;
    undo::moved(store, local, target_calendar, &moved, change);
    let target_id = OccurrenceId {
        calendar_id: target_calendar_id,
        uid: id.uid.clone(),
        recurrence_id: None,
    };
    // A moved Series' Occurrences have no single-occurrence lookup in
    // the target (their identities need the recurrence ID): return the
    // moved Series' replacements around the Occurrence that was edited.
    let views = find_event(store, &target_id)
        .map(|fresh| views::upserted_window(context, &fresh, display, around))
        .unwrap_or_default();
    Ok(MutationResult {
        upserted: views,
        removed: vec![OccurrenceId {
            calendar_id: id.calendar_id,
            uid: id.uid.clone(),
            recurrence_id: None,
        }],
        undo: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        contract::{EventFields, Scope, ZonedTime},
        store::{NewAccount, Store},
    };

    const STANDUP: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=Europe/Berlin:20261214T090000\r\n\
DTEND;TZID=Europe/Berlin:20261215T091500\r\n\
SUMMARY:Standup\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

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

    /// An Invitation from someone else, naming the user as an attendee.
    const INVITE: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:invite@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=America/New_York:20261216T090000\r\n\
DTEND;TZID=America/New_York:20261216T100000\r\n\
SUMMARY:Planning\r\n\
ORGANIZER;CN=Chair:mailto:chair@example.org\r\n\
ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\n\
ATTENDEE;PARTSTAT=ACCEPTED:mailto:other@example.org\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    /// A floating Event: its wall clock belongs to no zone.
    const FLOATING: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:floating@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000\r\n\
DTEND:20261214T110000\r\n\
SUMMARY:Floating\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    /// A Series whose Override lasts longer than the Primary: resizing it can
    /// invert the Primary.
    const SERIES_LONG: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:long@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\n\
DTEND:20261215T110000Z\r\n\
RRULE:FREQ=WEEKLY;COUNT=4\r\n\
SUMMARY:Long primary\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:long@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
RECURRENCE-ID:20261222T100000Z\r\n\
DTSTART:20261222T110000Z\r\n\
DTEND:20261222T130000Z\r\n\
SUMMARY:Long override\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

    const ZONE: &str = "Europe/Berlin";

    struct Fixture {
        _dir: tempfile::TempDir,
        store: Store,
        cal: CalendarId,
        /// A second Calendar of the same Account.
        other: CalendarId,
        /// A Calendar of another Account.
        elsewhere: CalendarId,
    }

    const NOBODY: Inviter<'_> = Inviter {
        me: &[],
        schedules: false,
    };

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let cal = store
            .add_calendar(account, "/dav/calendars/me/work/", "Work")
            .unwrap();
        let other = store
            .add_calendar(account, "/dav/calendars/me/home/", "Home")
            .unwrap();
        let other_account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.net/".into(),
                username: "me@example.net".into(),
                email_address: "me@example.net".into(),
            })
            .unwrap();
        let elsewhere = store
            .add_calendar(other_account, "/dav/calendars/me/other/", "Other")
            .unwrap();
        for (href, raw) in [
            ("/dav/calendars/me/work/standup.ics", STANDUP),
            ("/dav/calendars/me/work/weekly.ics", SERIES),
            ("/dav/calendars/me/work/invite.ics", INVITE),
            ("/dav/calendars/me/work/floating.ics", FLOATING),
            ("/dav/calendars/me/work/long.ics", SERIES_LONG),
        ] {
            store
                .record_server_copy(cal, href, Some("\"1\""), raw.as_bytes())
                .unwrap();
        }
        Fixture {
            _dir: dir,
            store,
            cal,
            other,
            elsewhere,
        }
    }

    fn id(cal: CalendarId, uid: &str, recurrence_id: Option<&str>) -> OccurrenceId {
        OccurrenceId {
            calendar_id: cal.raw(),
            uid: uid.into(),
            recurrence_id: recurrence_id.map(str::to_owned),
        }
    }

    fn titled(title: &str) -> EventFields {
        EventFields {
            title: Some(title.into()),
            ..EventFields::default()
        }
    }

    #[test]
    fn an_empty_edit_is_refused() {
        let mut f = fixture();
        let err = update(
            &mut f.store,
            &id(f.cal, "standup@tca", None),
            &EventFields::default(),
            Scope::All,
            ZONE,
        )
        .unwrap_err();
        assert!(err.message.contains("changes nothing"), "{err}");
    }

    #[test]
    fn a_move_needs_the_all_scope() {
        let mut f = fixture();
        let fields = EventFields {
            calendar_id: Some(f.other.raw()),
            ..titled("Moved")
        };
        let err = update(
            &mut f.store,
            &id(f.cal, "standup@tca", None),
            &fields,
            Scope::ThisOne,
            ZONE,
        )
        .unwrap_err();
        assert!(err.message.contains("moves the whole Event"), "{err}");
    }

    #[test]
    fn a_move_moves_the_whole_event_and_reports_the_delta() {
        let mut f = fixture();
        let fields = EventFields {
            calendar_id: Some(f.other.raw()),
            ..titled("Moved")
        };
        let result = update(
            &mut f.store,
            &id(f.cal, "standup@tca", None),
            &fields,
            Scope::All,
            ZONE,
        )
        .unwrap();
        assert_eq!(result.removed.len(), 1);
        assert_eq!(result.removed[0].calendar_id, f.cal.raw());
        assert!(!f.store.pending_changes().unwrap().is_empty());
    }

    #[test]
    fn a_move_across_accounts_is_refused() {
        let mut f = fixture();
        let fields = EventFields {
            calendar_id: Some(f.elsewhere.raw()),
            ..titled("Moved")
        };
        let err = update(
            &mut f.store,
            &id(f.cal, "standup@tca", None),
            &fields,
            Scope::All,
            ZONE,
        )
        .unwrap_err();
        assert!(err.message.contains("same Account"), "{err}");
    }

    #[test]
    fn a_rule_is_never_written_on_one_occurrence() {
        let mut f = fixture();
        let fields = EventFields {
            recurrence: Some(RecurrenceChange::Set {
                rule: crate::ical::Recurrence {
                    freq: crate::ical::RecurrenceFrequency::Weekly,
                    interval: 1,
                    weekdays: None,
                    end: crate::ical::RecurrenceEnd::Never,
                },
            }),
            ..EventFields::default()
        };
        let err = update(
            &mut f.store,
            &id(f.cal, "weekly@tca", Some("20261222T100000Z")),
            &fields,
            Scope::ThisOne,
            ZONE,
        )
        .unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Validation);
    }

    #[test]
    fn a_series_cannot_switch_between_timed_and_all_day() {
        let mut f = fixture();
        let fields = EventFields {
            all_day: Some(true),
            start: Some("2026-12-22".into()),
            end: Some("2026-12-23".into()),
            ..EventFields::default()
        };
        let err = update(
            &mut f.store,
            &id(f.cal, "weekly@tca", Some("20261222T100000Z")),
            &fields,
            Scope::ThisOne,
            ZONE,
        )
        .unwrap_err();
        assert!(
            err.message.contains("single Event") || err.message.contains("Series"),
            "{err}"
        );
    }

    #[test]
    fn a_switch_needs_both_endpoints() {
        let mut f = fixture();
        let fields = EventFields {
            all_day: Some(true),
            ..EventFields::default()
        };
        let err = update(
            &mut f.store,
            &id(f.cal, "standup@tca", None),
            &fields,
            Scope::All,
            ZONE,
        )
        .unwrap_err();
        assert!(err.message.contains("new start and end"), "{err}");
    }

    #[test]
    fn a_one_off_switches_to_all_day() {
        let mut f = fixture();
        let fields = EventFields {
            all_day: Some(true),
            start: Some("2026-12-14".into()),
            end: Some("2026-12-16".into()),
            ..EventFields::default()
        };
        let result = update(
            &mut f.store,
            &id(f.cal, "standup@tca", None),
            &fields,
            Scope::All,
            ZONE,
        )
        .unwrap();
        assert_eq!(result.upserted.len(), 1);
        assert!(result.upserted[0].all_day);
    }

    #[test]
    fn a_title_edit_upserts_the_changed_occurrence() {
        let mut f = fixture();
        let result = update(
            &mut f.store,
            &id(f.cal, "standup@tca", None),
            &titled("Renamed"),
            Scope::All,
            ZONE,
        )
        .unwrap();
        assert_eq!(result.upserted.len(), 1);
        assert_eq!(result.upserted[0].title, "Renamed");
        assert!(result.removed.is_empty());
    }

    #[test]
    fn this_and_following_splits_the_series() {
        let mut f = fixture();
        let result = update(
            &mut f.store,
            &id(f.cal, "weekly@tca", Some("20261215T100000Z")),
            &titled("Split"),
            Scope::ThisAndFollowing,
            ZONE,
        )
        .unwrap();
        assert_eq!(result.removed.len(), 1);
        assert!(result.removed[0].recurrence_id.is_none());
        assert!(!result.upserted.is_empty());
    }

    #[test]
    fn shown_as_keeps_only_the_instant_it_names() {
        let clock = TimeZone::get(ZONE).unwrap();
        let at: Timestamp = "2026-12-14T08:00:00Z".parse().unwrap();
        let exact = ZonedTime {
            local: "2026-12-14T09:00:00".into(),
            zone_id: Some(ZONE.into()),
            instant_utc: at.to_string(),
        };
        assert!(shown_as(
            &Some(TimeEdit::Zoned(exact)),
            at.as_second(),
            &clock
        ));
        assert!(shown_as(
            &Some(TimeEdit::Wall("2026-12-14T09:00".into())),
            at.as_second(),
            &clock
        ));
        assert!(!shown_as(
            &Some(TimeEdit::Wall("2026-12-14T08:00".into())),
            at.as_second(),
            &clock
        ));
        assert!(!shown_as(&None, at.as_second(), &clock));
    }

    #[test]
    fn adjusted_times_refuses_an_inverted_span() {
        let clock = TimeZone::get(ZONE).unwrap();
        let err =
            adjusted_times(&EventFields::default(), (100, 50), (100, 100), &clock).unwrap_err();
        assert!(err.message.contains("end after it starts"), "{err}");
        let at: Timestamp = "2026-12-14T08:00:00Z".parse().unwrap();
        let kept = adjusted_times(
            &EventFields {
                start: Some(TimeEdit::Wall("2026-12-14T09:00".into())),
                ..EventFields::default()
            },
            (at.as_second() + 60, at.as_second() + 7200),
            (at.as_second(), at.as_second() + 3600),
            &clock,
        )
        .unwrap();
        assert_eq!(kept, (at.as_second(), at.as_second() + 7200));
    }

    /// The instant a UTC wall clock names.
    fn utc(text: &str) -> i64 {
        format!("{text}:00Z")
            .parse::<Timestamp>()
            .unwrap()
            .as_second()
    }

    #[test]
    fn a_resize_that_would_invert_the_series_is_refused() {
        let f = fixture();
        let occurrence = id(f.cal, "long@tca", Some("20261222T100000Z"));
        let local = find_event(&f.store, &occurrence).unwrap();
        let fields = EventFields {
            start: Some(TimeEdit::Wall("2026-12-22T09:00".into())),
            end: Some(TimeEdit::Wall("2026-12-22T09:10".into())),
            ..EventFields::default()
        };
        let err = plan(
            &local,
            &occurrence,
            &fields,
            Scope::All,
            &TimeZone::get(ZONE).unwrap(),
            false,
            &NOBODY,
        )
        .unwrap_err();
        assert!(err.message.contains("invert the Series"), "{err}");
    }

    #[test]
    fn a_floating_events_wall_clock_is_read_on_utc() {
        let f = fixture();
        let occurrence = id(f.cal, "floating@tca", None);
        let local = find_event(&f.store, &occurrence).unwrap();
        let fields = EventFields {
            start: Some(TimeEdit::Wall("2026-12-14T11:00".into())),
            end: Some(TimeEdit::Wall("2026-12-14T12:00".into())),
            ..EventFields::default()
        };
        let resolved = plan(
            &local,
            &occurrence,
            &fields,
            Scope::All,
            &TimeZone::get(ZONE).unwrap(),
            false,
            &NOBODY,
        )
        .unwrap();
        assert_eq!(
            resolved.changes.times,
            Some((utc("2026-12-14T11:00"), utc("2026-12-14T12:00")))
        );
    }

    #[test]
    fn a_reminder_only_edit_is_allowed_where_a_field_edit_is_not() {
        let mut f = fixture();
        let invite = id(f.cal, "invite@tca", None);
        let reminders = EventFields {
            reminders: Some(vec![10]),
            ..EventFields::default()
        };
        update(&mut f.store, &invite, &reminders, Scope::All, ZONE).unwrap();
        let err = update(&mut f.store, &invite, &titled("Renamed"), Scope::All, ZONE).unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::ReadOnly);
    }

    #[test]
    fn an_all_scope_time_edit_shifts_the_primary_by_the_occurrences_delta() {
        let f = fixture();
        let occurrence = id(f.cal, "weekly@tca", Some("20261222T100000Z"));
        let local = find_event(&f.store, &occurrence).unwrap();
        let fields = EventFields {
            // The Override's shown start, and an end half an hour later.
            start: Some(TimeEdit::Wall("2026-12-22T12:00".into())),
            end: Some(TimeEdit::Wall("2026-12-22T12:30".into())),
            ..EventFields::default()
        };
        let resolved = plan(
            &local,
            &occurrence,
            &fields,
            Scope::All,
            &TimeZone::get(ZONE).unwrap(),
            false,
            &NOBODY,
        )
        .unwrap();
        // The Primary is 10:00–11:00Z, the Override 11:00–12:00Z: keeping the
        // start and stretching the end by 30 minutes shifts the Primary.
        assert_eq!(
            resolved.changes.times,
            Some((utc("2026-12-15T10:00"), utc("2026-12-15T10:30")))
        );
    }
}
