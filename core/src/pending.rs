// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Pending changes (issue #33, ADR 0005): the local half. Queueing applies
//! a change to the store at once and writes the user's *intent*; reads
//! replay the intents over the stored copies in memory (the store's
//! `occurrences`), and the push (`Sync::push_pending`) replays them onto
//! the server's freshest copy. Resolutions are the user's answers to a
//! Conflict, recorded here for the next push to carry out.

use std::{collections::HashSet, fmt};

use crate::{
    ical::{EventResource, ParseError, Patch, SplitError},
    intent::{Back, Intent, SplitPhase},
    logging::Sanitized,
    logging::{Category, Field, Level, Operation, Record},
    store::{CalendarId, ChangeId, ChangeState, PendingChange, Store, StoreError, Target},
};

/// Emits one Pending-lifecycle record for a queueing attempt, then hands
/// the result on unchanged: the change's id on success, its sanitised kind
/// on failure. `operation` names the mutation that queued it.
fn queued<T>(
    operation: Operation,
    result: Result<T, PendingError>,
    change: impl FnOnce(&T) -> Option<i64>,
) -> Result<T, PendingError> {
    match &result {
        Ok(value) => {
            let mut record = Record::new(Level::Debug, Category::Pending, operation)
                .field(Field::Kind("queued"));
            if let Some(id) = change(value) {
                record = record.field(Field::Id("change", id));
            }
            record.emit();
        }
        Err(err) => Record::new(Level::Warn, Category::Pending, operation)
            .with_error(err)
            .emit(),
    }
    result
}

/// A Conflict's machine-readable reason, stored beside the row and mapped
/// to the actions the UI offers: what the user can still decide.
pub const EVENT_GONE: &str = "event-gone";
pub const OCCURRENCE_GONE: &str = "occurrence-gone";
pub const ATTENDEE_GONE: &str = "attendee-gone";
pub const READ_ONLY: &str = "read-only";
pub const DELETE_RACES_EDIT: &str = "delete-races-edit";
pub const SPLIT_RACED: &str = "split-raced";
pub const UNREADABLE_INTENT: &str = "unreadable-intent";
pub const UNREADABLE_COPY: &str = "unreadable-copy";
/// A Move's target href already holds a different Event.
pub const MOVE_TARGET_TAKEN: &str = "move-target-taken";
/// The server changed the Event so that the edit no longer applies: a
/// move of one it made All-day or a Series.
pub const EDIT_NO_LONGER_APPLIES: &str = "edit-no-longer-applies";
/// A Reply's PUT was accepted but the read-back did not carry the answer
/// (decision #22): the popover shows it failed, and Retry re-sends it.
pub const REPLY_NOT_STORED: &str = "reply-not-stored";
/// The server refused this Reply (403, RFC 6638 §3.2.4.4): the Reply fails,
/// but the Calendar's other changes are not reverted.
pub const REPLY_REFUSED: &str = "reply-refused";
/// The Event a Move takes along has become a Meeting on the server: moving
/// it would cancel it for its attendees.
pub const MEETING_CANNOT_MOVE: &str = "meeting-cannot-move";
/// The server refused a change to a meeting the user organizes (403): the
/// change is kept for the user to settle, and the Calendar's other changes
/// are not reverted.
pub const SCHEDULING_REFUSED: &str = "scheduling-refused";
/// A Retry of an already stored answer reached no delivery attempt: the
/// server reported a failure, ignored `SCHEDULE-FORCE-SEND` or wrote no
/// status, so the Reply cannot be confirmed as resent.
pub const REPLY_NOT_RESENT: &str = "reply-not-resent";
/// What an Undo would restore or remove was changed on the server since.
pub const UNDO_CLASH: &str = "undo-clash";

/// As [`REPLY_NOT_RESENT`], for an attendee's Invitation the user asked to
/// have sent again.
pub const INVITATION_NOT_RESENT: &str = "invitation-not-resent";

/// A `Rejected by server: ⟨status⟩` Conflict, by the status the server
/// answered with.
pub fn rejected(status: u16) -> String {
    format!("rejected-{status}")
}

/// A rejected-status Conflict's reason text, if it is one.
pub fn rejected_status(reason: &str) -> Option<u16> {
    reason.strip_prefix("rejected-")?.parse().ok()
}

/// The reason a Calendar's read-only state reverted its changes, kept on
/// the reverted row: the notice reads it, dismissal drops the rows.
pub const READ_ONLY_CALENDAR: &str = "read-only-calendar";

/// Why a queueing or resolution failed.
#[derive(Debug)]
pub enum PendingError {
    Store(StoreError),
    /// The target's bytes are not a readable Event.
    Parse(ParseError),
    /// The target cannot be split where the caller asked.
    Split(SplitError),
    /// The change is not in the state this action needs.
    WrongState(String),
    /// A push is sending the change right now; it may land.
    InFlight,
}

impl fmt::Display for PendingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(err) => write!(f, "{err}"),
            Self::Parse(err) => write!(f, "{err}"),
            Self::Split(err) => write!(f, "{err}"),
            Self::WrongState(why) => write!(f, "{why}"),
            Self::InFlight => f.write_str("this change is being sent to the server right now"),
        }
    }
}

impl std::error::Error for PendingError {}

impl From<StoreError> for PendingError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl From<ParseError> for PendingError {
    fn from(err: ParseError) -> Self {
        Self::Parse(err)
    }
}

impl From<SplitError> for PendingError {
    fn from(err: SplitError) -> Self {
        Self::Split(err)
    }
}

/// Walks the Split tree under `root_href`: each descendant tail is
/// either preserved as its own Create at the seq of the Split that
/// composed it (push order preserved), or — when the user also deleted
/// it and it never reached the server — dropped with its row. Kept
/// descendants are not walked (their own intents still target them);
/// dropped ones are, so their kept descendants survive.
/// Preserved descendant Creates (href, inherited seq, payload) and
/// descendant rows to drop with a cancellation.
type SplitDescendants = (Vec<(String, i64, serde_json::Value)>, Vec<String>);

fn split_descendants(
    store: &Store,
    calendar: CalendarId,
    root_href: &str,
    all: &[crate::store::PendingChange],
) -> Result<SplitDescendants, PendingError> {
    let mut creates: Vec<(String, i64, serde_json::Value)> = Vec::new();
    let mut drops: Vec<String> = Vec::new();
    let mut seen: Vec<String> = vec![root_href.to_string()];
    let mut queue: Vec<String> = vec![root_href.to_string()];
    while let Some(parent) = queue.pop() {
        for change in all.iter().filter(|change| {
            change.target.calendar == calendar
                && change.target.href == parent
                // A reverted Split is settled history, not a live
                // descendant: promoting its tail to a pending Create
                // would resurrect, on a later writable push, a tail
                // the read-only reversion already stood down.
                && !matches!(change.state, crate::store::ChangeState::Reverted)
        }) {
            // A Redo of a Split makes one too.
            let Some(
                Intent::Split { href: child, .. }
                | Intent::Rejoin {
                    href: child,
                    split: true,
                    ..
                },
            ) = Intent::from_stored(&change.kind, &change.intent)
            else {
                continue;
            };
            if seen.contains(&child) {
                continue;
            }
            seen.push(child.clone());
            let Some(row) = store.server_copy(calendar, &child)? else {
                continue;
            };
            let child_deleted = all.iter().any(|other| {
                other.target.calendar == calendar
                    && other.target.href == child
                    // A reverted Delete was stood down with the
                    // read-only calendar: it no longer marks the
                    // child as deleted by the user.
                    && !matches!(other.state, crate::store::ChangeState::Reverted)
                    && matches!(
                        Intent::from_stored(&other.kind, &other.intent),
                        Some(Intent::Delete { .. })
                    )
            });
            if child_deleted && row.local {
                drops.push(child.clone());
                queue.push(child);
                continue;
            }
            if let Ok(event) = EventResource::parse(&row.raw) {
                let (_, payload) = Intent::Create {
                    uid: event.uid().to_owned(),
                    claimed: false,
                }
                .to_stored();
                creates.push((child, change.id.raw(), payload));
            }
        }
    }
    Ok((creates, drops))
}

/// Queues a locally created Event: its composed bytes become a local row
/// under `href`, and the create intent is what pushes them to the server.
pub fn queue_create(
    store: &mut Store,
    calendar: CalendarId,
    href: &str,
    raw: &[u8],
) -> Result<ChangeId, PendingError> {
    // The whole body, so a failure before the queue call (an unreadable
    // Event) leaves a record too.
    let result = (|| {
        let uid = EventResource::parse(raw)?.uid().to_owned();
        let (kind, payload) = Intent::Create {
            uid,
            claimed: false,
        }
        .to_stored();
        let target = Target {
            calendar,
            href: href.into(),
            recurrence_id: String::new(),
        };
        store
            .queue_local_row(calendar, href, raw, &target, kind, &payload)
            .map_err(PendingError::from)
    })();
    queued(Operation::new("create"), result, |id| Some(id.raw()))
}

/// Queues a retitle of the Event the target names.
pub fn queue_retitle(
    store: &Store,
    target: &Target,
    summary: &str,
) -> Result<ChangeId, PendingError> {
    let intent = Intent::Edit(crate::ical::Edit::SetSummary(summary.into()));
    let (kind, payload) = intent.to_stored();
    let result = store
        .queue_change(target, kind, &payload)
        .map_err(PendingError::from);
    queued(Operation::new("retitle"), result, |id| Some(id.raw()))
}

/// Ties an attendee change to the Event `target` holds now, so a replay never
/// invites anybody to a different one at the same href.
fn tied_to_event(
    store: &Store,
    target: &Target,
    mut changes: crate::ical::Changes,
) -> Result<crate::ical::Changes, PendingError> {
    if !changes.attendees.is_empty()
        && let Some(row) = store.server_copy(target.calendar, &target.href)?
    {
        changes.event_uid = Some(EventResource::parse(&row.raw)?.uid().to_owned());
    }
    Ok(changes)
}

/// Queues the user's edit of an Event's own fields.
pub fn queue_edit(
    store: &Store,
    target: &Target,
    changes: crate::ical::Changes,
) -> Result<ChangeId, PendingError> {
    let result = (|| {
        let changes = tied_to_event(store, target, changes)?;
        let intent = Intent::Edit(crate::ical::Edit::Update(changes));
        let (kind, payload) = intent.to_stored();
        store
            .queue_change(target, kind, &payload)
            .map_err(PendingError::from)
    })();
    queued(Operation::new("edit"), result, |id| Some(id.raw()))
}

/// Queues a "this one" edit: the intent replays over the server copy at
/// push time, so the Override is composed there and here alike.
pub fn queue_override(
    store: &Store,
    target: &Target,
    recurrence_id: &str,
    changes: crate::ical::Changes,
) -> Result<ChangeId, PendingError> {
    let intent = Intent::Edit(crate::ical::Edit::Occurrence {
        recurrence_id: recurrence_id.into(),
        changes: tied_to_event(store, target, changes)?,
    });
    let (kind, payload) = intent.to_stored();
    let result = store
        .queue_change(target, kind, &payload)
        .map_err(PendingError::from);
    queued(Operation::new("override"), result, |id| Some(id.raw()))
}

/// Queues a "this one" delete: exclusion of one Occurrence.
pub fn queue_exclude(
    store: &Store,
    target: &Target,
    recurrence_id: &str,
) -> Result<ChangeId, PendingError> {
    let intent = Intent::Exclude {
        recurrence_id: recurrence_id.into(),
    };
    let (kind, payload) = intent.to_stored();
    let result = store
        .queue_change(target, kind, &payload)
        .map_err(PendingError::from);
    queued(Operation::new("exclude"), result, |id| Some(id.raw()))
}

/// Queues a "this and following" delete: the Series ends before `at`.
pub fn queue_truncate(store: &Store, target: &Target, at: &str) -> Result<ChangeId, PendingError> {
    let intent = Intent::Truncate { at: at.into() };
    let (kind, payload) = intent.to_stored();
    let result = store
        .queue_change(target, kind, &payload)
        .map_err(PendingError::from);
    queued(Operation::new("truncate"), result, |id| Some(id.raw()))
}

/// Queues a Reply, amending the pending or conflicted one on the same
/// Invitation: an offline Reply is one intent the user may keep changing
/// until it reaches the organizer. `uid` is the answered Event's identity,
/// kept so a replay never answers a different Invitation at the same href.
pub fn queue_reply(
    store: &Store,
    target: &Target,
    uid: &str,
    attendee: &str,
    partstat: &str,
) -> Result<ChangeId, PendingError> {
    queue_reply_intent(store, target, uid, attendee, partstat, false)
}

/// Queues a Retry of an answer the server already stored: the same Reply,
/// marked to ask the server to send the REPLY again (RFC 6638 §3.2.7),
/// since an unchanged PARTSTAT need not produce one.
pub fn queue_reply_resend(
    store: &Store,
    target: &Target,
    uid: &str,
    attendee: &str,
    partstat: &str,
) -> Result<ChangeId, PendingError> {
    queue_reply_intent(store, target, uid, attendee, partstat, true)
}

fn queue_reply_intent(
    store: &Store,
    target: &Target,
    uid: &str,
    attendee: &str,
    partstat: &str,
    resend: bool,
) -> Result<ChangeId, PendingError> {
    let intent = Intent::Edit(crate::ical::Edit::SetPartstat {
        attendee: attendee.into(),
        partstat: partstat.into(),
        recurrence_id: target.recurrence_id.clone(),
        resend,
        uid: uid.into(),
    });
    let (kind, payload) = intent.to_stored();
    // A new Reply that fails is marked, whatever was dismissed before.
    let result = store
        .set_dismissed_reply_failures(target.calendar, &target.href, &[])
        .and_then(|()| store.queue_change_amending(target, kind, &payload))
        .map_err(PendingError::from);
    queued(Operation::new("reply"), result, |id| Some(id.raw()))
}

/// Queues the user's delete of the Event the target names, and applies it
/// locally at once: the row is tombstoned, so the view stops showing it,
/// and the delete intent is what carries the delete to the server.
///
/// Deleting a not-yet-claimed local Create cancels it instead: the row
/// and every change queued on it go away atomically, nothing ever
/// reached the server, and `None` comes back (there is no pending change
/// left). A Create a push already tried may have landed, so it is
/// reconciled by the normal path: the queued delete carries its
/// queue-time baseline like any other. `theirs` marks a delete of another
/// organizer's meeting, which replay re-checks against the server copy.
pub fn queue_delete(
    store: &mut Store,
    target: &Target,
    theirs: bool,
) -> Result<Option<ChangeId>, PendingError> {
    let row = store.server_copy(target.calendar, &target.href)?;
    if row.as_ref().is_some_and(|row| row.local) {
        let unclaimed_create = store.pending_changes()?.into_iter().any(|change| {
            change.target == *target
                && matches!(
                    Intent::from_stored(&change.kind, &change.intent),
                    Some(Intent::Create { claimed: false, .. })
                )
        });
        if unclaimed_create {
            // Preserve surviving Split descendants as Creates at the
            // seq of the Split that composed each, and drop deleted
            // ones — all in the cancellation transaction.
            let all_changes = store.pending_changes()?;
            let (creates, drops) =
                split_descendants(store, target.calendar, &target.href, &all_changes)?;
            let mut delete_rows = drops;
            delete_rows.push(target.href.clone());
            store.apply_cancellation(target.calendar, &delete_rows, &creates, None)?;
            return queued(Operation::new("delete"), Ok(None), |id| {
                id.map(ChangeId::raw)
            });
        }
    }
    // Queue first: the tombstone sweeps rows nothing refers to, and once
    // queued this row has a referrer. The baseline is the copy's ETag
    // now, at queue time — persisted in the intent so later replays of
    // earlier changes cannot move it.
    let row_is_local = row.as_ref().is_some_and(|row| row.local);
    let base_etag = row.and_then(|row| row.etag);
    let intent = Intent::Delete {
        force: false,
        base_etag,
        await_create: row_is_local,
        theirs,
        expected: None,
    };
    let (kind, payload) = intent.to_stored();
    let result = store
        .queue_delete_local(target, kind, &payload)
        .map(Some)
        .map_err(PendingError::from);
    queued(Operation::new("delete"), result, |id| id.map(ChangeId::raw))
}

/// Queues an Undo's restored values behind everything on the Event, and
/// behind `reverses`, the change they take back.
pub fn queue_restore(
    store: &mut Store,
    target: &Target,
    uid: &str,
    patch: Patch,
    reverses: Option<ChangeId>,
) -> Result<ChangeId, PendingError> {
    let intent = Intent::Restore {
        uid: uid.into(),
        patch,
    };
    let (kind, payload) = intent.to_stored();
    let result = store
        .atomically(|store| {
            let id = store.queue_change(target, kind, &payload)?;
            store.set_reverses(id, reverses).map(|()| id)
        })
        .map_err(PendingError::from);
    queued(Operation::new("restore"), result, |id| Some(id.raw()))
}

/// Queues the Undo of a Split: the target Series gets back what `patch`
/// says and the new Series `tail` at `href` goes, in one change, while the
/// target still reads as `expected`. With
/// `split` it is the Redo, which does the reverse.
#[allow(clippy::too_many_arguments)]
pub fn queue_rejoin(
    store: &mut Store,
    target: &Target,
    uid: &str,
    expected: &str,
    patch: Patch,
    href: &str,
    tail: &str,
    split: bool,
    reverses: Option<ChangeId>,
) -> Result<ChangeId, PendingError> {
    let intent = Intent::Rejoin {
        uid: uid.into(),
        expected: expected.into(),
        patch,
        href: href.into(),
        tail: tail.into(),
        split,
    };
    let (kind, payload) = intent.to_stored();
    let result = store
        .atomically(|store| {
            let id = if split {
                store.queue_local_row(
                    target.calendar,
                    href,
                    tail.as_bytes(),
                    target,
                    kind,
                    &payload,
                )?
            } else {
                store.queue_hiding(target, kind, &payload, href)?
            };
            store.set_reverses(id, reverses).map(|()| id)
        })
        .map_err(PendingError::from);
    queued(Operation::new("rejoin"), result, |id| Some(id.raw()))
}

/// Queues the Undo of a create: a delete of the Event that still reads as
/// `written`.
pub fn queue_guarded_delete(
    store: &mut Store,
    target: &Target,
    written: &str,
    reverses: Option<ChangeId>,
) -> Result<ChangeId, PendingError> {
    let intent = Intent::Delete {
        force: false,
        base_etag: None,
        await_create: false,
        theirs: false,
        expected: Some(written.into()),
    };
    let (kind, payload) = intent.to_stored();
    let result = store
        .atomically(|store| {
            let id = store.queue_delete_local(target, kind, &payload)?;
            store.set_reverses(id, reverses).map(|()| id)
        })
        .map_err(PendingError::from);
    queued(Operation::new("delete"), result, |id| Some(id.raw()))
}

/// Queues the Undo of a delete: the Event under its old UID at `href`, an
/// address nothing had before.
pub fn queue_restore_event(
    store: &mut Store,
    calendar: CalendarId,
    href: &str,
    raw: &[u8],
    reverses: Option<ChangeId>,
) -> Result<ChangeId, PendingError> {
    store.atomically(|store| {
        let id = queue_create(store, calendar, href, raw)?;
        store.set_reverses(id, reverses)?;
        Ok(id)
    })
}

/// Whether nothing of `change` can have reached the server and nothing
/// builds on it, so that dropping it takes it back whole. Stricter than
/// what [`discard_change`] allows: in any doubt it was sent.
pub(crate) fn never_sent(store: &Store, change: &PendingChange, all: &[PendingChange]) -> bool {
    change.state == ChangeState::Pending
        && !change.may_have_landed()
        && change.attempts == 0
        && !store.is_in_flight(change.id)
        && !all
            .iter()
            .any(|other| other.reverses == Some(change.id) || other.builds_on(change))
}

/// The changes a queued delete of their whole Event makes moot: a Conflict,
/// which the user can't settle any more because the deleted Event is not
/// shown, and what waits behind that Conflict without ever being sent. Only
/// changes of a single write: a Split or a Move may be half done on the
/// server. An Undo and the change it takes back settle together, so neither
/// is moot. They stay queued until the delete lands, for the user may still
/// take the delete back.
pub(crate) fn moot_behind_deletes(all: &[PendingChange]) -> HashSet<ChangeId> {
    let mut moot = HashSet::new();
    let mut conflicted = HashSet::new();
    for (at, change) in all.iter().enumerate() {
        let row = (change.target.calendar, change.target.href.as_str());
        let stuck = match change.state {
            ChangeState::Conflict(_) => true,
            ChangeState::Pending => {
                conflicted.contains(&row) && change.attempts == 0 && !change.may_have_landed()
            }
            ChangeState::Reverted => false,
        };
        let superseded = matches!(
            Intent::from_stored(&change.kind, &change.intent),
            Some(Intent::Edit(_) | Intent::Exclude { .. } | Intent::Truncate { .. })
        ) && change.reverses.is_none()
            && crate::undo::reversal_of(change.id, all).is_none()
            && all[at + 1..].iter().any(|later| {
                (later.target.calendar, later.target.href.as_str()) == row
                    && later.state == ChangeState::Pending
                    && matches!(
                        Intent::from_stored(&later.kind, &later.intent),
                        Some(Intent::Delete { .. })
                    )
            });
        if stuck && superseded {
            conflicted.insert(row);
            moot.insert(change.id);
        }
    }
    moot
}

/// Drops what the delete of `target`, which has just landed, made moot. Call
/// it before the delete itself is dropped: interrupted in between, the delete
/// is still there to finish.
pub(crate) fn drop_moot(store: &mut Store, target: &Target) -> Result<(), StoreError> {
    let all = store.pending_changes()?;
    let moot = moot_behind_deletes(&all);
    for change in all {
        if change.target.calendar == target.calendar
            && change.target.href == target.href
            && moot.contains(&change.id)
        {
            store.remove_change(change.id)?;
            crate::undo::forget(store, change.id);
            Record::new(Level::Info, Category::Pending, Operation::PENDING)
                .field(Field::Kind("discarded"))
                .field(Field::Id("change", change.id.raw()))
                .emit();
        }
    }
    Ok(())
}

/// Drops `change`, which ended in Conflict with nothing of it on the
/// server, together with the queued Undo that takes it back: the user
/// already asked for it to be gone. Whether there was one to drop: a change
/// of two writes that got halfway stays, and so does the Undo behind it.
pub(crate) fn drop_with_reversal(
    store: &mut Store,
    change: ChangeId,
) -> Result<bool, PendingError> {
    let all = store.pending_changes()?;
    let Some(reversal) = crate::undo::reversal_of(change, &all) else {
        return Ok(false);
    };
    let original = find_change(store, change)?;
    if half_landed(store, &original)? {
        return Ok(false);
    }
    // Another change waits on what the Undo restored: it needs the row.
    let built_on = all.iter().any(|other| other.builds_on(reversal));
    if built_on || reversal.may_have_landed() || reversal.state != ChangeState::Pending {
        return Ok(false);
    }
    // A refusal proves that a Create's claim holds nothing.
    let reversal = reversal.id;
    store.atomically(|store| {
        if let Some(Intent::Create { uid, .. }) =
            Intent::from_stored(&original.kind, &original.intent)
        {
            let unclaimed = Intent::Create {
                uid,
                claimed: false,
            };
            store.set_intent(change, &unclaimed.to_stored().1)?;
        }
        discard_change(store, reversal)?;
        discard_change(store, change)
    })?;
    Ok(true)
}

/// Refuses a discard by the user while tca still tries to finish the two
/// writes of a Rejoin: with only one of them done, Occurrences show twice.
/// A Conflict can be discarded, or it could never be cleared.
pub(crate) fn refuse_half_rejoined(
    store: &Store,
    change: &PendingChange,
) -> Result<(), PendingError> {
    let rejoins = matches!(
        Intent::from_stored(&change.kind, &change.intent),
        Some(Intent::Rejoin { .. })
    );
    if rejoins
        && change.state == ChangeState::Pending
        && change.may_have_landed()
        && !store.is_calendar_gone(change.target.calendar)?
    {
        return Err(PendingError::WrongState(
            "this change to a Series is half done on the server; the next sync finishes it".into(),
        ));
    }
    Ok(())
}

/// Whether one of the two writes of `change` stands on the server, or may.
fn half_landed(store: &Store, change: &PendingChange) -> Result<bool, PendingError> {
    use crate::intent::SplitPhase;
    Ok(match Intent::from_stored(&change.kind, &change.intent) {
        Some(Intent::Split { phase, .. } | Intent::Move { phase, .. }) => phase != SplitPhase::None,
        // The first write of a Redo is the new Series, of an Undo the old one.
        Some(Intent::Rejoin {
            href, split: true, ..
        }) => store
            .server_copy(change.target.calendar, &href)?
            .is_some_and(|row| !row.local),
        Some(Intent::Rejoin { patch, .. }) => store
            .server_copy(change.target.calendar, &change.target.href)?
            .and_then(|row| EventResource::parse(&row.raw).ok())
            .is_some_and(|old| patch.stands_in(&old)),
        _ => false,
    })
}

/// Queues a Split of the target Series at `at`, and applies it locally at
/// once: the old Series' view is truncated by the replay, the new Series'
/// composed bytes become a local row under `tail_href`, and the split
/// intent carries both writes to the server — the truncate first.
pub fn queue_split(
    store: &mut Store,
    target: &Target,
    at: &str,
    uid: &str,
    tail_href: &str,
    changes: Option<crate::ical::Changes>,
) -> Result<ChangeId, PendingError> {
    let row = store
        .server_copy(target.calendar, &target.href)?
        .ok_or_else(|| {
            PendingError::WrongState(format!("no stored copy to split at {}", target.href))
        })?;
    let mut series = EventResource::parse(&row.raw)?;
    // Compose from the local view: intents already queued on the head
    // (a retitle, say) replay over the stored copy first, so the tail
    // is born with what the user already sees. The push recomposes
    // from the server copy at push time regardless.
    for change in store.pending_changes()? {
        if change.target != *target || matches!(change.state, ChangeState::Reverted) {
            continue;
        }
        if let Some(intent) = Intent::from_stored(&change.kind, &change.intent) {
            let _ = intent.replay_over(&mut series);
        }
    }
    let tail = series.split_tail(at, uid)?;
    // The "this and following" edit lands on the tail's Primary, exactly
    // as the push composes it from the server copy.
    let tail = match &changes {
        Some(changes) => {
            let mut parsed = EventResource::parse(&tail)?;
            series
                .retime_tail(&mut parsed, at, changes)
                .map_err(|err| PendingError::WrongState(err.to_string()))?;
            parsed.to_bytes()
        }
        None => tail,
    };
    let intent = Intent::Split {
        at: at.into(),
        uid: uid.into(),
        href: tail_href.into(),
        phase: SplitPhase::None,
        changes: changes
            .map(|changes| tied_to_event(store, target, changes))
            .transpose()?,
    };
    let (kind, payload) = intent.to_stored();
    let result = store
        .queue_local_row(target.calendar, tail_href, &tail, target, kind, &payload)
        .map_err(PendingError::from);
    queued(Operation::new("split"), result, |id| Some(id.raw()))
}

/// Queues moving the target Event to another Calendar: the moved bytes
/// become a local row in the target Calendar, the source row is
/// tombstoned at once, and one Move intent carries both server writes
/// (create in the target, then delete in the source) so the move is
/// discardable as one change while it is still pending.
///
/// A not-yet-claimed local Create in the source is cancelled whole
/// first — nothing of it reached the server — and the move then only
/// creates in the target. A claimed one lands at its own push first
/// (queue order), and the move's delete leg waits for that landing.
pub fn queue_move(
    store: &mut Store,
    target: &Target,
    target_calendar: crate::store::CalendarId,
    target_href: &str,
    raw: &[u8],
    pre_raw: &[u8],
    changes: Option<crate::ical::Changes>,
) -> Result<ChangeId, PendingError> {
    queue_move_guarded(
        store,
        target,
        target_calendar,
        target_href,
        raw,
        pre_raw,
        changes,
        None,
    )
}

/// [`queue_move`], or with `back` the Undo of one.
#[allow(clippy::too_many_arguments)]
pub(crate) fn queue_move_guarded(
    store: &mut Store,
    target: &Target,
    target_calendar: crate::store::CalendarId,
    target_href: &str,
    raw: &[u8],
    pre_raw: &[u8],
    changes: Option<crate::ical::Changes>,
    back: Option<Back>,
) -> Result<ChangeId, PendingError> {
    let uid = EventResource::parse(raw)?.uid().to_owned();
    let row = store
        .server_copy(target.calendar, &target.href)?
        .ok_or_else(|| {
            PendingError::WrongState(format!("no stored copy to move at {}", target.href))
        })?;
    // An unclaimed local Create is cancelled inside the move's own
    // transaction (see queue_move_local): nothing of it reached the
    // server, and the move then only creates in the target.
    let mut cancel: Option<crate::store::OwnedCancellation> = None;
    let (base_etag, await_create) = if row.local {
        let unclaimed_create = store.pending_changes()?.into_iter().any(|change| {
            change.target == *target
                && matches!(
                    Intent::from_stored(&change.kind, &change.intent),
                    Some(Intent::Create { claimed: false, .. })
                )
        });
        if unclaimed_create {
            let all_changes = store.pending_changes()?;
            let (creates, drops) =
                split_descendants(store, target.calendar, &target.href, &all_changes)?;
            let mut delete_rows = drops;
            delete_rows.push(target.href.clone());
            cancel = Some((delete_rows, creates));
            (None, false)
        } else {
            (None, true)
        }
    } else {
        (row.etag.clone(), false)
    };
    let intent = Intent::Move {
        calendar_id: target_calendar.raw(),
        href: target_href.into(),
        uid,
        phase: SplitPhase::None,
        base_etag,
        await_create,
        changes,
        back,
    };
    let (kind, payload) = intent.to_stored();
    let result = store
        .queue_move_local(
            target_calendar,
            target_href,
            raw,
            target,
            kind,
            &payload,
            cancel
                .as_ref()
                .map(|(rows, creates)| (rows.as_slice(), creates.as_slice())),
            pre_raw,
        )
        .map_err(PendingError::from);
    queued(Operation::new("move"), result, |id| Some(id.raw()))
}

/// Drops a Pending change and restores the local view. A Create takes
/// its local row with it — nothing ever reached the server — and a
/// Split takes its new Series' row and everything queued on it after.
pub fn discard_change(store: &mut Store, change: ChangeId) -> Result<(), PendingError> {
    let result = discard_change_inner(store, change);
    match &result {
        Ok(()) => Record::new(Level::Info, Category::Pending, Operation::PENDING)
            .field(Field::Kind("discarded"))
            .field(Field::Id("change", change.raw()))
            .emit(),
        Err(err) => Record::new(Level::Warn, Category::Pending, Operation::PENDING)
            .with_error(err)
            .field(Field::Id("change", change.raw()))
            .emit(),
    }
    result
}

fn discard_change_inner(store: &mut Store, change: ChangeId) -> Result<(), PendingError> {
    if store.is_in_flight(change) {
        return Err(PendingError::InFlight);
    }
    let found = find_change(store, change)?;
    let calendar = found.target.calendar;
    let calendar_gone = store.is_calendar_gone(calendar)?;
    match Intent::from_stored(&found.kind, &found.intent) {
        Some(Intent::Create { claimed, .. }) => {
            if claimed && !calendar_gone {
                // The PUT may already be on the wire or landed: removing
                // the row here would let the landing response resurrect
                // it with no intent left. A queued Delete reconciles.
                return Err(PendingError::WrongState(
                    "this Create is already being sent; queue a Delete instead".into(),
                ));
            }
            // The create intent cascades away with the row.
            drop_new_row(store, calendar, found.target.href, None)?;
        }
        Some(Intent::Rejoin {
            href, split: false, ..
        }) => store.cancel_delete(change, calendar, &href)?,
        // The new Series already stands on the server: the next pull says
        // what became of it.
        Some(Intent::Rejoin { href, .. })
            if store
                .server_copy(calendar, &href)?
                .is_none_or(|row| !row.local) =>
        {
            store.remove_change(change)?;
        }
        Some(Intent::Rejoin { href, .. }) => drop_new_row(store, calendar, href, Some(change))?,
        Some(Intent::Split { href, phase, .. }) => {
            if phase != SplitPhase::None && !calendar_gone {
                // A truncate was attempted (and may have landed): dropping
                // the tail now could discard Occurrences only it still
                // holds. Complete the Split (retry) instead — a
                // definitively rejected attempt clears the phase first,
                // so an ordinary discard stays available then.
                return Err(PendingError::WrongState(
                    "this Split's truncate is in flight on the server; retry it to finish".into(),
                ));
            }
            drop_new_row(store, calendar, href, Some(change))?;
        }
        Some(Intent::Move {
            calendar_id,
            href,
            phase,
            ..
        }) => {
            if phase != SplitPhase::None && !calendar_gone {
                // The create in the target may already have landed:
                // dropping the move could strand that copy. Complete
                // the move (retry) instead.
                return Err(PendingError::WrongState(
                    "this Move's create is in flight on the server; retry it to finish".into(),
                ));
            }
            discard_move(store, &found, CalendarId::from_raw(calendar_id), href)?;
        }
        Some(Intent::Delete { .. }) => {
            // Discarding the Delete restores the server copy in the local view.
            // A server-side delete noticed meanwhile is the next pull's
            // to confirm, not this discard's to decide. One transaction:
            // a crash between untombstoning and removing the intent
            // would leave the Delete queued over a live row.
            store.cancel_delete(change, calendar, &found.target.href)?;
        }
        _ => store.remove_change(change)?,
    }
    Ok(())
}

/// Drops the row a discarded change composed at `href`, and `change` with it:
/// `None` for a Create, which cascades away with its row. Its Split descendants are preserved as
/// Creates (at their Split's seq) or dropped in the same transaction.
fn drop_new_row(
    store: &mut Store,
    calendar: CalendarId,
    href: String,
    change: Option<ChangeId>,
) -> Result<(), PendingError> {
    let all_changes = store.pending_changes()?;
    let (creates, mut delete_rows) = split_descendants(store, calendar, &href, &all_changes)?;
    delete_rows.push(href);
    store.apply_cancellation(calendar, &delete_rows, &creates, change)?;
    Ok(())
}

/// Takes back the Move `found` to `target_calendar`, one that may still be
/// discarded: its create there was never sent, or its own Calendar is Gone.
fn discard_move(
    store: &mut Store,
    found: &PendingChange,
    target_calendar: CalendarId,
    target_href: String,
) -> Result<(), PendingError> {
    let all_changes = store.pending_changes()?;
    // A later Move already targets this move's destination as
    // its source: cancelling this move would delete that
    // destination row and orphan the later move's preview in
    // its calendar with nothing to push it. Discard in reverse
    // queue order — the later move first.
    // The downstream Move is the one whose *source* (its
    // change target) is this move's destination.
    let downstream = all_changes.iter().any(|other| {
        other.id != found.id
            && other.target.calendar == target_calendar
            && other.target.href == target_href
            && matches!(
                Intent::from_stored(&other.kind, &other.intent),
                Some(Intent::Move { .. })
            )
    });
    if downstream {
        return Err(PendingError::WrongState(
            "a later Move starts at this move's destination; discard that one first".into(),
        ));
    }
    // A source cancelled away when the move was queued (it was
    // an unclaimed local Create) is restored as one, from the
    // target row's bytes. The restore, the target cancellation
    // and removing the move are one transaction (discard_move).
    // Restore-as-Create when the source row is a local one
    // whose Create was cancelled (no Create intent stands for
    // it any more); a server row just untombstones.
    let restore_raw = match store.server_copy(found.target.calendar, &found.target.href)? {
        Some(row) => {
            (row.local && !is_source_created_elsewhere(found, &all_changes)).then_some(row.raw)
        }
        None => store
            .server_copy(target_calendar, &target_href)?
            .map(|row| row.raw),
    };
    let (creates, mut delete_rows) =
        split_descendants(store, target_calendar, &target_href, &all_changes)?;
    delete_rows.push(target_href.clone());
    store.discard_move(
        &found.target,
        target_calendar,
        &target_href,
        &delete_rows,
        &creates,
        restore_raw.as_deref(),
        found.id,
    )?;
    Ok(())
}

/// Whether another change in `all` still creates the row the Move `found`
/// starts at: that row is only untombstoned then, with no second Create.
fn is_source_created_elsewhere(found: &PendingChange, all: &[PendingChange]) -> bool {
    let source = &found.target;
    all.iter().any(
        |other| match Intent::from_stored(&other.kind, &other.intent) {
            Some(Intent::Create { .. }) => other.target == *source,
            // An earlier Move creating this source (chained moves
            // A->B->C, discarding B->C).
            Some(Intent::Move {
                calendar_id, href, ..
            }) => {
                other.id != found.id && calendar_id == source.calendar.raw() && href == source.href
            }
            // A pending Split whose tail this source is (the Split intent
            // targets the head).
            Some(Intent::Split { href, .. }) => {
                other.target.calendar == source.calendar && href == source.href
            }
            _ => false,
        },
    )
}

fn find_change(
    store: &Store,
    change: ChangeId,
) -> Result<crate::store::PendingChange, PendingError> {
    store
        .pending_changes()?
        .into_iter()
        .find(|pending| pending.id == change)
        .ok_or_else(|| PendingError::WrongState("no such Pending change".into()))
}

/// Retries a Conflicted change: back to pending, fresh, so the next push
/// replays it onto the server's current copy. For a delete that raced a
/// server-side edit this replays the race — the forced form is the
/// resolution that deletes anyway.
pub fn retry_change(store: &Store, change: ChangeId) -> Result<(), PendingError> {
    let result = find_change(store, change).and_then(|_| {
        store.mark_pending(change)?;
        Ok(())
    });
    match &result {
        Ok(()) => Record::new(Level::Info, Category::Pending, Operation::PENDING)
            .field(Field::Kind("retried"))
            .field(Field::Id("change", change.raw()))
            .emit(),
        Err(err) => Record::new(Level::Warn, Category::Pending, Operation::PENDING)
            .with_error(err)
            .field(Field::Id("change", change.raw()))
            .emit(),
    }
    result
}

/// "Delete anyway": a delete that raced a server-side edit deletes the
/// fresh copy too. The intent records the user's word, so every later
/// replay — and every later reader — sees the same race decided.
pub fn resolve_delete_anyway(store: &Store, change: ChangeId) -> Result<(), PendingError> {
    let found = find_change(store, change)?;
    let Some(mut intent) = Intent::from_stored(&found.kind, &found.intent) else {
        return Err(PendingError::WrongState(
            "only a delete can delete anyway".into(),
        ));
    };
    match &mut intent {
        Intent::Delete { force, .. } => *force = true,
        _ => {
            return Err(PendingError::WrongState(
                "only a delete can delete anyway".into(),
            ));
        }
    }
    let (_, payload) = intent.to_stored();
    store.set_intent(change, &payload)?;
    store.mark_pending(change)?;
    Ok(())
}

/// "Restore with my change": the Event was deleted on the server while an
/// edit waited, so the deletion stands — and the user's word can stand
/// with it, as a new row at a fresh href under the same UID. The intent is
/// replayed over the last known copy to compose that row; the Conflict it
/// answers is answered.
pub fn resolve_restore(
    store: &mut Store,
    change: ChangeId,
    new_href: &str,
) -> Result<ChangeId, PendingError> {
    let found = find_change(store, change)?;
    let intent = Intent::from_stored(&found.kind, &found.intent).ok_or_else(|| {
        PendingError::WrongState("an unreadable intent cannot be restored".into())
    })?;
    if intent.is_reply() {
        return Err(PendingError::WrongState(
            "a Reply to a deleted Invitation needs no restoring".into(),
        ));
    }
    if !matches!(intent, Intent::Edit(_)) {
        // Restoring is an edit's resolution: a Split restored this way
        // would queue only its truncated head and strand the tail.
        return Err(PendingError::WrongState(
            "only an edit can be restored with your change".into(),
        ));
    }
    let row = store
        .server_copy(found.target.calendar, &found.target.href)?
        .ok_or_else(|| PendingError::WrongState("the last known copy is gone".into()))?;
    let mut event = EventResource::parse(&row.raw)?;
    intent
        .replay_over(&mut event)
        .map_err(|err| PendingError::WrongState(format!("the change no longer applies: {err}")))?;
    let created = queue_create(store, found.target.calendar, new_href, &event.to_bytes())?;
    store.remove_change(change)?;
    Ok(created)
}

/// The user's version of a Conflicted change as `.ics` bytes, for "Copy as
/// .ics": the intent replayed over the last known copy. A rejected write's
/// bytes are the copy the push stored before it was refused, with the
/// intent on top — what the user would have sent, in full.
pub fn change_bytes(store: &Store, change: ChangeId) -> Result<Vec<u8>, PendingError> {
    let found = find_change(store, change)?;
    // A Split's user version is its tail: the head copy alone would
    // export the truncated Series and lose the future it was cut for.
    if let Some(Intent::Split { href, .. }) = Intent::from_stored(&found.kind, &found.intent)
        && let Some(tail) = store.server_copy(found.target.calendar, &href)?
    {
        return Ok(tail.raw);
    }
    let row = store
        .server_copy(found.target.calendar, &found.target.href)?
        .ok_or_else(|| PendingError::WrongState("the last known copy is gone".into()))?;
    let mut event = EventResource::parse(&row.raw)?;
    if let Some(intent) = Intent::from_stored(&found.kind, &found.intent) {
        intent.replay_over(&mut event).map_err(|err| {
            PendingError::WrongState(format!("the change no longer applies: {err}"))
        })?;
    }
    Ok(event.to_bytes())
}

/// "The truncate landed — finish it": the user's explicit confirmation
/// for a Split stuck in Attempted (its PUT was answered only by a
/// receipt, or not at all, so no direct response ever confirmed it).
/// This is an attestation, not an inference: no bound-matching or
/// unchanged-copy heuristic promotes the attempt. The Split goes back
/// to pending as Confirmed, and the next push creates the saved tail.
pub fn resolve_confirm_truncate(store: &Store, change: ChangeId) -> Result<(), PendingError> {
    let found = find_change(store, change)?;
    let intent = Intent::from_stored(&found.kind, &found.intent).ok_or_else(|| {
        PendingError::WrongState("an unreadable intent cannot be confirmed".into())
    })?;
    let Intent::Split {
        at,
        uid,
        href,
        phase,
        changes,
    } = intent
    else {
        return Err(PendingError::WrongState(
            "only a Split has a truncate to confirm".into(),
        ));
    };
    if phase == SplitPhase::None {
        return Err(PendingError::WrongState(
            "this Split never attempted its truncate".into(),
        ));
    }
    let confirmed = Intent::Split {
        at,
        uid,
        href,
        phase: SplitPhase::Confirmed,
        changes,
    };
    if !store.set_intent_checked(change, &confirmed.to_stored().1)? {
        return Err(PendingError::WrongState("no such Pending change".into()));
    }
    store.mark_pending(change)?;
    Ok(())
}

impl Sanitized for PendingError {
    fn kind(&self) -> &'static str {
        match self {
            Self::Store(_) => "store",
            Self::Parse(_) => "parse",
            Self::Split(_) => "split",
            Self::WrongState(_) => "wrong_state",
            Self::InFlight => "in_flight",
        }
    }
}
