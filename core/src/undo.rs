// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! How Calendar reverses its own actions (ADR 0026). Each Event action
//! leaves a [`Part`] in the shared history, saying what it changed. Undoing
//! it withdraws the change if nothing of it was ever sent, and otherwise
//! queues a guarded change behind it that takes it back.

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

use crate::{
    api::ApiError,
    contract::{MutationResult, OccurrenceId, fresh_name},
    history::{
        Action, ActionKind, Direction, Domain, History, Obstacle, Refusal, Tally, UndoOutcome,
    },
    ical::{EventResource, Patch},
    intent::{Back, Intent},
    pending::{self, PendingError},
    store::{CalendarId, ChangeId, ChangeState, LocalEvent, PendingChange, Store, StoredCalendar},
    views,
};

/// What a write replaces on the server, saved with its Pending change before
/// it is sent. Once the write settles it says what the change really did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Replaced {
    /// An edit's fields, with the values on either side.
    Fields(Patch),
    /// The whole Event a create wrote or a delete removed.
    Event(String),
    /// Both sides of a Split: what the old Series lost, that Series as it
    /// was left, and the new one.
    Split {
        head: Patch,
        old: String,
        tail: String,
    },
    /// The edits a Move carried, and the Event as it arrived.
    Moved { patch: Patch, after: String },
}

/// What an action did to one Event.
#[derive(Clone, Debug)]
enum Step {
    Changed(Patch),
    Created(String),
    Removed(String),
    /// Gone again before anything of it was sent, and never on the server
    /// before that: no attendee ever knew of it.
    Dropped(String),
    /// A Split took `head` off the Event, which now reads `old`, and made the
    /// Series `tail` of it.
    Split {
        head: Patch,
        old: String,
        tail: String,
    },
    /// An Undo joined the two again.
    Joined {
        head: Patch,
        old: String,
        tail: String,
    },
    /// It came here from another Calendar, edited by `patch` on the way.
    Moved {
        from: CalendarId,
        patch: Patch,
        after: String,
    },
    /// An import brought in somebody else's Meeting: that stays.
    Theirs,
}

/// One Event an action changed, as Calendar keeps it. It is named by its UID, not its
/// address: an Event restored at a new address is still this one.
#[derive(Clone, Debug)]
struct Part {
    calendar: CalendarId,
    uid: String,
    step: Step,
    /// The Pending change that carries it, until that settles.
    change: Option<ChangeId>,
}

impl Part {
    /// The part that takes this one back, in `calendar` and carried by
    /// `change`.
    fn turned(&self, calendar: CalendarId, change: Option<ChangeId>) -> Self {
        Self {
            calendar,
            step: match &self.step {
                Step::Changed(patch) => Step::Changed(patch.reversed()),
                Step::Created(raw) => Step::Removed(raw.clone()),
                Step::Removed(raw) => Step::Created(brought_back(raw)),
                Step::Dropped(raw) => Step::Created(raw.clone()),
                Step::Split { head, old, tail } => Step::Joined {
                    head: head.reversed(),
                    old: taken_back(head, old).unwrap_or_default(),
                    tail: tail.clone(),
                },
                Step::Joined { head, old, tail } => Step::Split {
                    head: head.reversed(),
                    old: taken_back(head, old).unwrap_or_default(),
                    tail: brought_back(tail),
                },
                Step::Moved { patch, after, .. } => Step::Moved {
                    from: self.calendar,
                    patch: patch.reversed(),
                    after: taken_back(patch, after).unwrap_or_default(),
                },
                Step::Theirs => Step::Theirs,
            },
            change,
            ..self.clone()
        }
    }
}

/// What an Undo did, with the Occurrences it changed.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoResult {
    pub outcome: UndoOutcome,
    pub changed: Option<MutationResult>,
}

impl From<UndoOutcome> for UndoResult {
    /// An Undo that changed nothing.
    fn from(outcome: UndoOutcome) -> Self {
        Self {
            outcome,
            changed: None,
        }
    }
}

/// Why an action was not reversed.
enum Stop {
    Refused(Refusal),
    Failed(Obstacle),
    Error(ApiError),
}

impl<E: Into<ApiError>> From<E> for Stop {
    fn from(err: E) -> Self {
        Self::Error(err.into())
    }
}

fn pending_error(err: PendingError) -> ApiError {
    crate::contract::pending_error(err)
}

fn text(event: &EventResource) -> String {
    String::from_utf8_lossy(&event.to_bytes()).into_owned()
}

/// [`EventResource::brought_back`], for an Event kept as text.
pub(crate) fn brought_back(raw: &str) -> String {
    EventResource::parse(raw.as_bytes())
        .map_or_else(|_| raw.to_owned(), |event| text(&event.brought_back()))
}

/// Whether `event` is the user's to take back: somebody else's Meeting is
/// not, as its organizer may already have been told.
fn own(store: &Store, calendar: CalendarId, event: &EventResource) -> bool {
    !event.organizer_with_attendees()
        || store
            .user_addresses(calendar)
            .is_ok_and(|me| !event.organized_by_another(&me))
}

fn record(
    store: &Store,
    kind: ActionKind,
    event: &EventResource,
    calendar: CalendarId,
    step: Option<Step>,
    change: Option<ChangeId>,
) {
    let parts = step.map(|step| {
        vec![Part {
            calendar,
            uid: event.uid().to_owned(),
            step,
            change,
        }]
    });
    store.history().record(
        Domain::Calendar,
        kind,
        event.summary().unwrap_or_default(),
        parts,
    );
}

/// Records a new Event.
pub(crate) fn created(store: &Store, calendar: CalendarId, raw: &[u8], change: ChangeId) {
    if let Ok(event) = EventResource::parse(raw) {
        let step = own(store, calendar, &event).then(|| Step::Created(text(&event)));
        record(
            store,
            ActionKind::Create,
            &event,
            calendar,
            step,
            Some(change),
        );
    }
}

/// Records a change to the Event itself, in whichever scope. One that
/// changed nothing is no action. It is queued by now, so a failed read must
/// not report it as failed too, only leave it an action Undo can't reverse.
pub(crate) fn changed(store: &Store, kind: ActionKind, before: &LocalEvent, change: ChangeId) {
    let Ok(Some(after)) = store.local_event(before.calendar, before.event.uid()) else {
        irreversible(store, kind, before);
        return;
    };
    let patch = Patch::between(&before.event, &after.event);
    if !patch.is_empty() {
        let covered = patch.only_reminders()
            || (own(store, before.calendar, &before.event)
                && own(store, before.calendar, &after.event));
        record(
            store,
            kind,
            &after.event,
            before.calendar,
            covered.then_some(Step::Changed(patch)),
            Some(change),
        );
    }
}

/// Records a Split of `before` that made the Series `tail_uid`. A failed
/// read is as for [`changed`].
pub(crate) fn split(store: &Store, before: &LocalEvent, tail_uid: &str, change: ChangeId) {
    let read = |uid| store.local_event(before.calendar, uid).ok().flatten();
    let head = read(before.event.uid());
    let tail = read(tail_uid);
    let step = head.zip(tail).and_then(|(head, tail)| {
        own(store, before.calendar, &tail.event).then(|| Step::Split {
            head: Patch::between(&before.event, &head.event),
            old: text(&head.event),
            tail: text(&tail.event),
        })
    });
    record(
        store,
        ActionKind::Edit,
        &before.event,
        before.calendar,
        step,
        Some(change),
    );
}

/// Records the deletion of a whole Event. `change` is `None` for one that
/// was never sent and is simply gone.
pub(crate) fn deleted(store: &Store, event: &LocalEvent, change: Option<ChangeId>) {
    let step = own(store, event.calendar, &event.event).then(|| {
        let raw = text(&event.event);
        if change.is_some() || store.was_revived(event.calendar, event.event.uid()) {
            Step::Removed(raw)
        } else {
            Step::Dropped(raw)
        }
    });
    record(
        store,
        ActionKind::Delete,
        &event.event,
        event.calendar,
        step,
        change,
    );
}

/// Records an action Undo can only explain.
pub(crate) fn irreversible(store: &Store, kind: ActionKind, event: &LocalEvent) {
    record(store, kind, &event.event, event.calendar, None, None);
}

/// Records the move of `before` to `calendar`, where it now reads `moved`.
pub(crate) fn moved(
    store: &Store,
    before: &LocalEvent,
    calendar: CalendarId,
    moved: &EventResource,
    change: ChangeId,
) {
    let step = own(store, calendar, moved).then(|| Step::Moved {
        from: before.calendar,
        patch: Patch::between(&before.event, moved),
        after: text(moved),
    });
    record(store, ActionKind::Move, moved, calendar, step, Some(change));
}

/// Records an import, one action however many Events it queued.
pub(crate) fn imported(
    store: &Store,
    calendar: CalendarId,
    events: Vec<(EventResource, ChangeId)>,
) {
    let title = match events.as_slice() {
        [] => return,
        [(only, _)] => only.summary().unwrap_or_default(),
        _ => String::new(),
    };
    let parts = events
        .into_iter()
        .map(|(event, change)| Part {
            calendar,
            uid: event.uid().to_owned(),
            step: if own(store, calendar, &event) {
                Step::Created(text(&event))
            } else {
                Step::Theirs
            },
            change: Some(change),
        })
        .collect::<Vec<Part>>();
    let ours = parts.iter().any(|part| !matches!(part.step, Step::Theirs));
    store.history().record(
        Domain::Calendar,
        ActionKind::Import,
        title,
        ours.then_some(parts),
    );
}

/// Forgets the action a discarded change carried: it never took effect.
pub(crate) fn forget(store: &Store, change: ChangeId) {
    store
        .history()
        .forget(|part: &Part| part.change == Some(change));
}

/// Corrects what the history says of a settled change: what it replaced on
/// the server may not be what tca showed when the user acted. `reversal` is
/// the queued change that takes it back, whose action restores just that.
pub(crate) fn settled(
    history: &mut History,
    change: ChangeId,
    reversal: Option<ChangeId>,
    replaced: Option<&Replaced>,
) {
    correct(history, change, reversal, replaced);
    for part in history.parts_mut::<Part>() {
        if part.change == Some(change) {
            part.change = None;
        }
    }
}

/// [`settled`], for a change that is not done yet but whose Event is
/// already kept as the server has it.
pub(crate) fn correct(
    history: &mut History,
    change: ChangeId,
    reversal: Option<ChangeId>,
    replaced: Option<&Replaced>,
) {
    for part in history.parts_mut::<Part>() {
        let itself = part.change == Some(change);
        if !itself && (reversal.is_none() || part.change != reversal) {
            continue;
        }
        match (&mut part.step, replaced) {
            (Step::Changed(patch), Some(Replaced::Fields(really))) => {
                *patch = if itself {
                    really.clone()
                } else {
                    really.reversed()
                };
            }
            (
                Step::Split { head, old, tail } | Step::Joined { head, old, tail },
                Some(Replaced::Split {
                    head: really,
                    old: left,
                    tail: stands,
                }),
            ) => {
                if itself {
                    *head = really.clone();
                    old.clone_from(left);
                } else if let Some(raw) = taken_back(really, left) {
                    *head = really.reversed();
                    *old = raw;
                }
                tail.clone_from(stands);
            }
            (
                Step::Moved { patch, after, .. },
                Some(Replaced::Moved {
                    patch: really,
                    after: arrived,
                }),
            ) => {
                if itself {
                    *patch = really.clone();
                    after.clone_from(arrived);
                } else if let Some(raw) = taken_back(really, arrived) {
                    *patch = really.reversed();
                    *after = raw;
                }
            }
            (Step::Created(raw) | Step::Removed(raw), Some(Replaced::Event(really))) => {
                raw.clone_from(really);
                if !itself {
                    *raw = brought_back(raw);
                }
            }
            _ => {}
        }
    }
}

/// The intent of a queued reversal once the change it takes back settled,
/// when what that replaced makes a difference to it.
pub(crate) fn corrected(intent: Intent, replaced: &Replaced) -> Option<Intent> {
    match (intent, replaced) {
        (Intent::Restore { uid, .. }, Replaced::Fields(really)) => Some(Intent::Restore {
            uid,
            patch: really.reversed(),
        }),
        (
            Intent::Delete {
                force,
                base_etag,
                await_create,
                theirs,
                expected: Some(_),
            },
            Replaced::Event(really),
        ) => Some(Intent::Delete {
            force,
            base_etag,
            await_create,
            theirs,
            expected: Some(really.clone()),
        }),
        (
            Intent::Rejoin {
                uid, href, split, ..
            },
            Replaced::Split { head, old, tail },
        ) => Some(Intent::Rejoin {
            uid,
            expected: old.clone(),
            patch: head.reversed(),
            href,
            tail: if split {
                brought_back(tail)
            } else {
                tail.clone()
            },
            split,
        }),
        (
            Intent::Move {
                calendar_id,
                href,
                uid,
                phase,
                base_etag,
                await_create,
                changes,
                back: Some(_),
            },
            Replaced::Moved { patch, after },
        ) => Some(Intent::Move {
            calendar_id,
            href,
            uid,
            phase,
            base_etag,
            await_create,
            changes,
            back: Some(Back {
                expected: after.clone(),
                patch: patch.reversed(),
            }),
        }),
        _ => None,
    }
}

/// The Event `after` as it was before `patch`.
pub(crate) fn taken_back(patch: &Patch, after: &str) -> Option<String> {
    let mut event = EventResource::parse(after.as_bytes()).ok()?;
    patch.reversed().apply(&mut event).ok()?;
    Some(text(&event))
}

/// Turns `action`, taken from the history for `direction`, and files it
/// where it belongs next. Redo is the same guarded reversal as Undo: what it
/// takes back is what Undo restored.
pub fn turn(
    store: &mut Store,
    direction: Direction,
    action: Action,
    display_zone: &str,
) -> Result<UndoResult, ApiError> {
    let view = action.view();
    let Some(parts) = action.parts::<Part>().cloned() else {
        return Ok(UndoOutcome::Refused {
            action: view,
            reason: Refusal::Unsupported,
        }
        .into());
    };
    // Read first: once reversed, a failure would hide that it was.
    let read = crate::api::display_zone(display_zone)
        .and_then(|display| Ok((display, views::Context::of(store)?)));
    let (display, context) = match read {
        Ok(read) => read,
        Err(err) => {
            store.history().keep(direction, action);
            return Err(err);
        }
    };
    let (mut turned, mut left) = (Vec::new(), Vec::new());
    let (mut refusals, mut obstacle, mut error) = (Vec::new(), None, None);
    let mut touched = Vec::new();
    let mut notifies = false;
    for part in parts {
        if error.is_some() {
            left.push(part);
            continue;
        }
        match reverse(store, &part) {
            Ok((back, told)) => {
                notifies |= told;
                turned.push(back);
                touched.push(part);
            }
            Err(Stop::Refused(reason)) => refusals.push(reason),
            Err(Stop::Failed(why)) => {
                obstacle.get_or_insert(why);
                left.push(part);
            }
            Err(Stop::Error(err)) => {
                error = Some(err);
                left.push(part);
            }
        }
    }
    let done = turned.len();
    // What was turned or refused is told now or never, so an error behind it
    // only leaves the rest waiting.
    let told = done + refusals.len();
    let tally = Tally {
        turned: done,
        refusals,
        waiting: left.len(),
        obstacle,
        notifies,
    };
    store.history().turned(direction, &action, left, turned);
    if let Some(err) = error
        && told == 0
    {
        return Err(err);
    }
    let outcome = tally.outcome(view);
    let changed = (done > 0).then(|| delta(store, &context, &touched, &display));
    Ok(UndoResult { outcome, changed })
}

fn uid_of(raw: &str) -> Option<String> {
    EventResource::parse(raw.as_bytes())
        .ok()
        .map(|event| event.uid().to_owned())
}

/// The parts' Events as they are now.
fn delta(
    store: &Store,
    context: &views::Context,
    parts: &[Part],
    display: &TimeZone,
) -> MutationResult {
    let mut result = MutationResult {
        upserted: Vec::new(),
        removed: Vec::new(),
        undo: None,
    };
    for part in parts {
        let other = match &part.step {
            Step::Split { tail, .. } | Step::Joined { tail, .. } => {
                uid_of(tail).map(|uid| (part.calendar, uid))
            }
            Step::Moved { from, .. } => Some((*from, part.uid.clone())),
            _ => None,
        };
        for (calendar, uid) in [Some((part.calendar, part.uid.clone())), other]
            .into_iter()
            .flatten()
        {
            let id = OccurrenceId {
                calendar_id: calendar.raw(),
                uid,
                recurrence_id: None,
            };
            match store.local_event(calendar, &id.uid) {
                Ok(Some(local)) if local.event.is_series() => {
                    let around = jiff::Timestamp::now().as_second();
                    result
                        .upserted
                        .extend(views::upserted_window(context, &local, display, around));
                }
                _ => result
                    .upserted
                    .extend(views::upserted(store, context, &id, display)),
            }
            result.removed.push(id);
        }
    }
    result
}

/// An address nothing in `calendar` had before.
fn fresh_href(calendar: &StoredCalendar) -> String {
    format!(
        "{}/{}.ics",
        calendar.href.trim_end_matches('/'),
        fresh_name()
    )
}

/// The Calendar, if an Undo can change it now.
fn usable(store: &Store, id: CalendarId) -> Result<StoredCalendar, Stop> {
    let calendar = store
        .calendar(id)?
        .ok_or(Stop::Refused(Refusal::CalendarGone))?;
    if calendar.gone {
        return Err(Stop::Refused(Refusal::CalendarGone));
    }
    if calendar.read_only {
        return Err(Stop::Refused(Refusal::CalendarReadOnly));
    }
    if calendar.disabled {
        return Err(Stop::Failed(Obstacle::CalendarDisabled {
            name: calendar.display_name,
        }));
    }
    Ok(calendar)
}

/// Whether the server may tell attendees that `part` was taken back.
fn notifies(store: &Store, part: &Part) -> Result<bool, Stop> {
    if !views::Context::of(store)?.scheduling(part.calendar) {
        return Ok(false);
    }
    let meeting = |raw: &str| {
        EventResource::parse(raw.as_bytes()).is_ok_and(|event| event.organizer_with_attendees())
    };
    Ok(match &part.step {
        Step::Created(raw) | Step::Removed(raw) => meeting(raw),
        // Both change, and either may have attendees alone.
        Step::Split { old, tail, .. } | Step::Joined { old, tail, .. } => {
            meeting(old) || meeting(tail)
        }
        // Only a later revision is news to them.
        Step::Changed(patch) => store
            .local_event(part.calendar, &part.uid)?
            .is_some_and(|local| {
                let mut undone = local.event.clone();
                patch.reversed().apply(&mut undone).is_ok()
                    && undone.last_sequence() > local.event.last_sequence()
            }),
        // A Meeting does not change its Calendar.
        Step::Moved { .. } | Step::Dropped(_) | Step::Theirs => false,
    })
}

/// Takes `part` back. The answer is the part that takes that back in turn,
/// and whether attendees may hear of it.
fn reverse(store: &mut Store, part: &Part) -> Result<(Part, bool), Stop> {
    if matches!(part.step, Step::Theirs) {
        return Err(Stop::Refused(Refusal::Unsupported));
    }
    let changes = store.pending_changes()?;
    let original = part
        .change
        .and_then(|id| changes.iter().find(|change| change.id == id));
    // Told before the Calendar's own state: that it became read-only is why
    // the change never got there.
    if original.is_some_and(|change| change.state == ChangeState::Reverted) {
        return Err(Stop::Refused(Refusal::NeverReached));
    }
    let calendar = usable(store, part.calendar)?;
    // A Move changes both Calendars.
    let home = match &part.step {
        Step::Moved { from, .. } => Some(usable(store, *from)?),
        _ => None,
    };
    let home_id = home.as_ref().map_or(part.calendar, |home| home.id);
    if let Some(change) = original {
        let conflict = matches!(change.state, ChangeState::Conflict(_));
        if conflict || pending::never_sent(store, change, &changes) {
            return Ok((withdraw(store, part, change, home_id)?, false));
        }
    }
    let reverses = original.map(|change| change.id);
    if store.live_resources_with_uid(part.calendar, &part.uid)? > 1 {
        return Err(Stop::Failed(Obstacle::Unsettled));
    }
    let told = notifies(store, part)?;
    let change = queue_reversal(store, part, &calendar, home.as_ref(), reverses)?;
    Ok((part.turned(home_id, Some(change)), told))
}

/// Queues the change that takes `part` back, unless the Event is no longer
/// as the action left it. `home` is the Calendar a Move left.
fn queue_reversal(
    store: &mut Store,
    part: &Part,
    calendar: &StoredCalendar,
    home: Option<&StoredCalendar>,
    reverses: Option<ChangeId>,
) -> Result<ChangeId, Stop> {
    let local = store.local_event(part.calendar, &part.uid)?;
    match (&part.step, local) {
        (Step::Theirs, _) => Err(Stop::Refused(Refusal::Unsupported)),
        (Step::Removed(_) | Step::Dropped(_), Some(_)) => Err(Stop::Refused(Refusal::AlreadyBack)),
        (Step::Removed(raw) | Step::Dropped(raw), None) => {
            let href = fresh_href(calendar);
            let raw = match part.step {
                Step::Dropped(_) => raw.clone(),
                _ => {
                    store.note_revived(part.calendar, &part.uid);
                    brought_back(raw)
                }
            };
            pending::queue_restore_event(store, part.calendar, &href, raw.as_bytes(), reverses)
                .map_err(|err| pending_error(err).into())
        }
        (_, None) => Err(Stop::Refused(Refusal::Gone)),
        (Step::Created(raw), Some(local)) => {
            let unchanged = EventResource::parse(raw.as_bytes())
                .is_ok_and(|written| written.same_content(&local.event));
            if !unchanged {
                return Err(Stop::Refused(Refusal::Changed));
            }
            pending::queue_guarded_delete(store, &crate::contract::whole(&local), raw, reverses)
                .map_err(|err| pending_error(err).into())
        }
        (Step::Split { head, old, tail } | Step::Joined { head, old, tail }, Some(local)) => {
            queue_split_reversal(store, part, calendar, &local, (head, old, tail), reverses)
        }
        (Step::Moved { patch, after, .. }, Some(local)) => {
            let home = home.expect("a Move names both Calendars");
            queue_move_back(store, part, home, &local, (patch, after), reverses)
        }
        (Step::Changed(patch), Some(local)) => {
            let patch = patch.reversed();
            if patch.apply(&mut local.event.clone()).is_err() {
                return Err(Stop::Refused(Refusal::Changed));
            }
            pending::queue_restore(
                store,
                &crate::contract::whole(&local),
                &part.uid,
                patch,
                reverses,
            )
            .map_err(|err| pending_error(err).into())
        }
    }
}

/// Discards `change`, which carries `part` and was never sent or is in
/// Conflict. The answer is the part that takes that back in turn, in
/// `calendar`.
fn withdraw(
    store: &mut Store,
    part: &Part,
    change: &PendingChange,
    calendar: CalendarId,
) -> Result<Part, Stop> {
    match pending::discard_change(store, change.id) {
        // What a withdrawn Undo took back may still be queued: it
        // carries the action again.
        Ok(()) => {
            let mut turned = part.turned(calendar, change.reverses);
            // A sync may have fetched a newer Event since its deletion.
            if let Step::Removed(_) = &part.step
                && let Some(back) = store.local_event(part.calendar, &part.uid)?
            {
                turned.step = Step::Created(text(&back.event));
            }
            if let Step::Created(raw) = &part.step
                && !matches!(change.state, ChangeState::Conflict(_))
                && change.reverses.is_none()
                && !store.was_revived(part.calendar, &part.uid)
            {
                turned.step = Step::Dropped(raw.clone());
            }
            Ok(turned)
        }
        // Half of it may stand on the server: only finishing it can
        // tell what there is to take back.
        Err(PendingError::WrongState(_) | PendingError::InFlight) => {
            Err(Stop::Failed(Obstacle::Unsettled))
        }
        Err(err) => Err(pending_error(err).into()),
    }
}

/// Joins a Split again, or splits what an Undo joined: `head` is what that
/// changed in the Event, `old` the Event since, `tail` the new Series.
fn queue_split_reversal(
    store: &mut Store,
    part: &Part,
    calendar: &StoredCalendar,
    local: &LocalEvent,
    (head, old, tail): (&Patch, &str, &str),
    reverses: Option<ChangeId>,
) -> Result<ChangeId, Stop> {
    let split = matches!(part.step, Step::Joined { .. });
    let patch = head.reversed();
    let wanted = EventResource::parse(tail.as_bytes()).map_err(|err| pending_error(err.into()))?;
    let new_series = store.local_event(part.calendar, wanted.uid())?;
    let href = match &new_series {
        Some(_) if split => return Err(Stop::Refused(Refusal::AlreadyBack)),
        Some(there) if there.event.same_content(&wanted) => there.href.clone(),
        Some(_) => return Err(Stop::Refused(Refusal::Changed)),
        None if split => fresh_href(calendar),
        None => return Err(Stop::Refused(Refusal::Gone)),
    };
    let unchanged =
        EventResource::parse(old.as_bytes()).is_ok_and(|left| left.same_content(&local.event));
    if !unchanged || patch.apply(&mut local.event.clone()).is_err() {
        return Err(Stop::Refused(Refusal::Changed));
    }
    pending::queue_rejoin(
        store,
        &crate::contract::whole(local),
        &part.uid,
        old,
        patch,
        &href,
        &if split {
            brought_back(tail)
        } else {
            tail.to_owned()
        },
        split,
        reverses,
    )
    .map_err(|err| pending_error(err).into())
}

/// Moves an Event back to `home`, without the edit `patch` its Move made on
/// the way. It arrived as `after`.
fn queue_move_back(
    store: &mut Store,
    part: &Part,
    home: &StoredCalendar,
    local: &LocalEvent,
    (patch, after): (&Patch, &str),
    reverses: Option<ChangeId>,
) -> Result<ChangeId, Stop> {
    if store.local_event(home.id, &part.uid)?.is_some() {
        return Err(Stop::Refused(Refusal::AlreadyBack));
    }
    let unchanged = EventResource::parse(after.as_bytes())
        .is_ok_and(|arrived| arrived.same_content(&local.event));
    let patch = patch.reversed();
    let mut restored = local.event.clone();
    if !unchanged || patch.apply(&mut restored).is_err() {
        return Err(Stop::Refused(Refusal::Changed));
    }
    let back = Back {
        expected: after.to_owned(),
        patch,
    };
    store
        .atomically(|store| {
            let change = pending::queue_move_guarded(
                store,
                &crate::contract::whole(local),
                home.id,
                &fresh_href(home),
                &restored.to_bytes(),
                &local.event.to_bytes(),
                None,
                Some(back),
            )?;
            store.set_reverses(change, reverses)?;
            Ok(change)
        })
        .map_err(|err| pending_error(err).into())
}

/// Whether `change` takes back another one, for the push to settle both.
pub(crate) fn reversal_of(change: ChangeId, changes: &[PendingChange]) -> Option<&PendingChange> {
    changes.iter().find(|other| other.reverses == Some(change))
}
