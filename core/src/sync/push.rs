// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Pushing Pending changes onto the server: one `push` entry per change
//! (claim, ownership check, replay, attempt, settlement) and the five
//! intent replays (`create`, `edit`, `delete`, `move`, `split`) behind it.
//!
//! Three exclusion layers surround a push, all kept: the per-Calendar turn
//! (`exclusive`, held by the caller), the durable push claim
//! (`begin_push`/`InFlight`, owned here), and the per-resource ordering
//! (`blocked` in the caller, which never lets a later intent pass an
//! unresolved earlier one on the same href).

use std::cell::Cell;
use std::sync::Mutex;

use jiff::Timestamp;
use url::Url;

use crate::{
    account::checked_url,
    ical::{EditError, EventResource, Patch, SplitError, is_task_only},
    intent::{Intent, SplitPhase},
    logging::{Category, Field, Level, Operation, Record},
    mutex::lock,
    pending,
    store::{CalendarId, ChangeId, PendingChange, PushClaim, Store, StoredCalendar},
    undo::Replaced,
};

use super::{
    Credentials, DeleteConfirmation, PutConfirmation, Resource, Sync, SyncError, backoff,
    calendar_exists, calendar_url, lock_unless_dormant, resource_url, revert_calendar,
};

/// A push's claim on one Pending change. Dropped once `settled` (its
/// outcome recorded — an error after a write still records the attempt),
/// it releases the claim so the next push can retry. Unsettled it stays
/// claimed: a push that stops without recording anything, maybe after its
/// write landed.
struct InFlight<'a> {
    store: &'a Mutex<Store>,
    change: ChangeId,
    settled: bool,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if self.settled {
            // A failed clear leaves a leftover claim a later settled
            // push clears; Drop cannot do more.
            let _ = lock(self.store).end_push(self.change);
        }
    }
}

impl Sync {
    /// Pushes one claimed change: takes the durable claim, checks the change
    /// still belongs to a live Calendar, replays it, and records what the
    /// attempt settled at. `now` dates the backoff a retry may earn.
    ///
    /// The three exclusion layers around it are named in the module docs;
    /// this entry owns only the claim (and the [`InFlight`] guard that
    /// releases it), never the per-Calendar turn or the per-resource
    /// ordering.
    pub(super) fn push(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        now: Timestamp,
    ) -> Result<Outcome, SyncError> {
        let revision = change.revision;
        // Still backing off from an earlier failure: not tried this run,
        // and nothing later on its resource may pass it.
        if change.next_attempt_at.is_some_and(|next| next > now) {
            return Ok(Outcome::at(OutcomeKind::BackingOff, revision));
        }
        match lock(store).begin_push(change.id)? {
            PushClaim::Claimed => {}
            // Removed since the push read it, or settled meanwhile by
            // another push - as a Conflict, maybe: nothing later on its
            // resource may pass it this run.
            PushClaim::Gone => return Ok(Outcome::at(OutcomeKind::Gone, revision)),
            // Another push is sending it: wait behind it, like one
            // backing off.
            PushClaim::Busy => return Ok(Outcome::at(OutcomeKind::Busy, revision)),
        }
        // Whether an earlier push may have landed something of it.
        let sent_before = change.may_have_landed();
        // As it stands now: an earlier change this run settled may have
        // corrected what an Undo waiting behind it restores.
        let current = lock(store)
            .pending_changes()?
            .into_iter()
            .find(|pending| pending.id == change.id);
        let Some(change) = &current else {
            lock(store).end_push(change.id)?;
            return Ok(Outcome::at(OutcomeKind::Gone, revision));
        };
        let revision = change.revision;
        // Removed between the claim and the write: the cascade took the
        // claimed row with it, and the change must not upload after its
        // Account is gone.
        match calendar_exists(store, creds.account, calendar.id) {
            Ok(true) => {}
            Ok(false) => {
                lock(store).end_push(change.id)?;
                return Ok(Outcome::at(OutcomeKind::Abandoned, revision));
            }
            Err(err) => {
                let _ = lock(store).end_push(change.id);
                return Err(err);
            }
        }
        // Disabled meanwhile: this change and the rest are held until the
        // Calendar is re-enabled (ADR 0010). A change whose push has begun
        // finishes: stopping between its requests would leave the server
        // half-written. Not an error: what landed is counted, and the other
        // Calendars still push.
        if let Err(err) = lock_unless_dormant(store, calendar.id) {
            let _ = lock(store).end_push(change.id);
            return match err {
                SyncError::Dormant => Ok(Outcome::at(OutcomeKind::Held, revision)),
                err => Err(err),
            };
        }
        let mut claim = InFlight {
            store,
            change: change.id,
            settled: false,
        };
        Record::new(Level::Trace, Category::Pending, Operation::PENDING)
            .field(Field::Id("change", change.id.raw()))
            .field(Field::Id("calendar", calendar.id.raw()))
            .field(Field::Kind("attempted"))
            .emit();
        // Whether this push sent a write for the change: a 401 after one
        // (on its read-back, say) proves nothing about whether it landed.
        let wrote = Cell::new(false);
        let replayed = self
            .replay(store, creds, calendar, change, &wrote)
            .and_then(|outcome| keep_refused_meeting(store, calendar, change, outcome));
        let outcome = match replayed {
            Ok(outcome) => self.settle(store, change, outcome, now, &wrote, sent_before)?,
            Err(SyncError::Unauthorized) => {
                let _ = lock(store).set_needs_login(creds.account, true);
                claim.settled = if wrote.get() {
                    // Refused after a write went out (on its read-back):
                    // the write may have landed. Record the attempt
                    // unconditionally, even if the intent was amended
                    // mid-push (a revision-checked record would miss
                    // then) - then release the claim so a later push can
                    // retry. If recording fails the claim stays to
                    // prevent discarding a possibly landed write.
                    lock(store)
                        .note_unconfirmed_attempt(change.id, None)
                        .is_ok()
                } else {
                    // Refused before anything was written.
                    true
                };
                return Err(SyncError::Unauthorized);
            }
            Err(err) => {
                // The push stopped without a verdict, maybe after its write
                // landed (a store failure saving the read-back, say).
                // Record the attempt unconditionally, then release the
                // claim for a retry - unless recording failed, when the
                // claim stays.
                claim.settled = lock(store)
                    .note_unconfirmed_attempt(change.id, None)
                    .is_ok();
                return Err(err);
            }
        };
        // A read-only Calendar reverts every Pending change of it; the
        // claim is released only once that revert is recorded, so its
        // failure leaves the claim in place for the retry.
        let outcome = match outcome.kind {
            OutcomeKind::ReadOnlyCalendar => Outcome::at(
                OutcomeKind::Reverted(revert_calendar(store, calendar.id)?),
                outcome.revision,
            ),
            kind => Outcome::at(kind, outcome.revision),
        };
        claim.settled = true;
        Ok(outcome)
    }

    /// Drops a change that ended in Conflict without landing, with the Undo
    /// queued behind it. Whether there was one.
    fn drop_undone(&self, store: &Mutex<Store>, change: &PendingChange) -> Result<bool, SyncError> {
        let mut store = lock(store);
        let waiting = store.pending_changes()?;
        if crate::undo::reversal_of(change.id, &waiting).is_none() {
            return Ok(false);
        }
        // The verdict is in: the claim guards nothing any more.
        store.end_push(change.id)?;
        // One that can't be dropped stays the user's Conflict to settle.
        Ok(pending::drop_with_reversal(&mut store, change.id).unwrap_or(false))
    }

    /// Records what one replayed attempt settled at: a Conflict is marked at
    /// the outcome's own revision (never the current one), a retry earns its
    /// backoff, and everything else the replay already settled.
    fn settle(
        &self,
        store: &Mutex<Store>,
        change: &PendingChange,
        outcome: Outcome,
        now: Timestamp,
        wrote: &Cell<bool>,
        inherited: bool,
    ) -> Result<Outcome, SyncError> {
        let revision = outcome.revision;
        match outcome.kind {
            // Nothing of it reached the server, now or earlier, and the user
            // has already undone it: both changes go.
            OutcomeKind::Conflict(_) if !inherited && self.drop_undone(store, change)? => {
                Ok(Outcome::at(OutcomeKind::Discarded, revision))
            }
            OutcomeKind::Conflict(reason) => {
                let marked = lock(store).mark_conflict_at_revision(change.id, revision, &reason)?;
                let kind = if marked {
                    OutcomeKind::Conflict(reason)
                } else {
                    // The change moved on (an amendment or another push
                    // settled it): this outcome names a revision that is no
                    // longer current, so it settles nothing.
                    OutcomeKind::Superseded
                };
                Ok(Outcome::at(kind, revision))
            }
            kind @ (OutcomeKind::RetryLater | OutcomeKind::NoValidator) => {
                if wrote.get() {
                    // A write went out but no verdict came back (a 500
                    // read-back, a missing validator): durable retry
                    // bookkeeping, even if the intent was amended while
                    // its write was in flight. The amendment reset the
                    // attempt count, so the backoff comes from the row as
                    // it stands now, not from the claimed revision's
                    // snapshot (issue #226).
                    let store = lock(store);
                    let attempts = store.attempts(change.id)?.unwrap_or(change.attempts);
                    let next = now.checked_add(backoff(attempts)).unwrap_or(Timestamp::MAX);
                    store.note_unconfirmed_attempt(change.id, Some(next))?;
                } else {
                    let next = now
                        .checked_add(backoff(change.attempts))
                        .unwrap_or(Timestamp::MAX);
                    lock(store).note_attempt_at_revision(change.id, revision, Some(next))?;
                }
                Ok(Outcome::at(kind, revision))
            }
            kind => Ok(Outcome::at(kind, revision)),
        }
    }

    /// Replays one intent onto the server's freshest copy. A 412 means
    /// fetch again and replay again (ADR 0005), a bounded number of times;
    /// a Conflict comes back only when the intent no longer applies.
    fn replay(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let intent = match Intent::from_stored(&change.kind, &change.intent) {
            Some(intent) => intent,
            None => {
                return Ok(Outcome::at(
                    OutcomeKind::Conflict(pending::UNREADABLE_INTENT.into()),
                    change.revision,
                ));
            }
        };
        // A change to a Move's destination waits for the Move itself:
        // the destination copy does not exist on the server until the
        // Move creates it (under its source Calendar's push), and
        // pushing the change first would read as the Event being gone.
        if !matches!(intent, Intent::Move { .. }) {
            let destination_pending = {
                let store = lock(store);
                let move_pending = store.pending_changes()?.iter().any(|other| {
                    other.id != change.id
                        && matches!(
                            Intent::from_stored(&other.kind, &other.intent),
                            Some(Intent::Move {
                                calendar_id,
                                ref href,
                                ..
                            }) if calendar_id == change.target.calendar.raw()
                                && href == &change.target.href
                        )
                });
                // A destination Delete waits for the whole Move to
                // settle, not just its create leg: deleting the copy
                // the Move still needs would strand the source delete.
                let delete_behind_move = matches!(intent, Intent::Delete { .. }) && move_pending;
                delete_behind_move
                    || (move_pending
                        && !store
                            .server_copy(change.target.calendar, &change.target.href)?
                            .is_some_and(|row| !row.local))
            };
            if destination_pending {
                return Ok(Outcome::at(OutcomeKind::RetryLater, change.revision));
            }
        }
        // A restored Event waits until the one its delete removes is gone:
        // a server takes a UID only once.
        if let Intent::Create { uid, .. } = &intent {
            let store = lock(store);
            let mut leaving = false;
            for other in store.pending_changes()? {
                leaving |= other.id < change.id
                    && other.kind == "delete"
                    && other.state != crate::store::ChangeState::Reverted
                    && other.target.calendar == change.target.calendar
                    && store
                        .server_copy(other.target.calendar, &other.target.href)?
                        .and_then(|row| EventResource::parse(&row.raw).ok())
                        .is_some_and(|event| event.uid() == uid);
            }
            if leaving {
                return Ok(Outcome::at(OutcomeKind::RetryLater, change.revision));
            }
        }
        // The revision each outcome applies at is carried by the outcome
        // itself: the snapshot revision, unless this push's own phase
        // transitions (each bumps it) produced a newer token. Applying it
        // anywhere else would let an earlier push's outcome settle a newer
        // revision another push owns.
        match intent {
            Intent::Create { uid, .. } => {
                self.push_create(store, creds, calendar, change, &uid, wrote)
            }
            Intent::Rejoin { .. } => {
                self.push_rejoin(store, creds, calendar, change, &intent, wrote)
            }
            Intent::Edit(_)
            | Intent::Exclude { .. }
            | Intent::Truncate { .. }
            | Intent::Restore { .. } => {
                self.push_edit(store, creds, calendar, change, &intent, wrote)
            }
            Intent::Move { .. } => self.push_move(store, creds, calendar, change, &intent, wrote),
            Intent::Delete { .. } => {
                self.push_delete(store, creds, calendar, change, &intent, wrote)
            }
            Intent::Split { .. } => self.push_split(store, creds, calendar, change, &intent, wrote),
        }
    }

    /// Fetches a resource for replay and parses it: what stands there now,
    /// gone (absent, or a task took its href), or present but unreadable.
    fn fetch_fresh(&self, creds: &Credentials, url: &Url) -> Result<Fresh, SyncError> {
        match self.read_resource(creds, url) {
            Ok(Some(fresh)) => Ok(match parse_fresh(&fresh.raw) {
                Ok(event) => Fresh::Present(Box::new(FetchedEvent { fresh, event })),
                Err(()) if is_task_only(&fresh.raw) => Fresh::Gone,
                Err(()) => Fresh::Unreadable,
            }),
            Ok(None) => Ok(Fresh::Gone),
            // A failed fetch is no verdict on the intent — the server
            // answered nothing usable — so it backs off like any other
            // failed push. Only fatal kinds propagate.
            Err(err) => match classify(err) {
                Ok(_) => Ok(Fresh::Unavailable),
                Err(fatal) => Err(fatal),
            },
        }
    }

    /// Persists a verified Create ETag into a waiting Delete's intent:
    /// only a validator attributable to the Create write itself (its
    /// PUT answered with the same ETag the read-back then carried)
    /// qualifies — an adopted collision's ETag may already be another
    /// client's edit, and never becomes the baseline.
    /// A create collided at its href: an earlier attempt may have landed
    /// and lost its answer. What stands there with this UID is this Event,
    /// so it is adopted; anything else is the user's Conflict to decide.
    #[allow(clippy::too_many_arguments)]
    fn adopt_if_landed(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        url: &Url,
        href: &str,
        uid: &str,
        change: &PendingChange,
        revision: u32,
    ) -> Result<Outcome, SyncError> {
        match self.read_resource(creds, url) {
            Ok(Some(found)) if parse_fresh(&found.raw).is_ok_and(|event| event.uid() == uid) => {
                lock(store).record_server_copy_keeping_delete(
                    change.target.calendar,
                    href,
                    found.etag.as_deref(),
                    &found.raw,
                    None,
                )?;
                lock(store).remove_change_at_revision(change.id, revision)?;
                Ok(Outcome::at(OutcomeKind::Pushed, revision))
            }
            Ok(_) => {
                // Whatever stands there is not this Event (or is
                // unreadable): for a Create intent the collision is
                // definitive proof the PUT never landed, so release
                // the claim before conflicting — a claimed Conflict
                // could neither be discarded nor resolved without
                // deleting the foreign Event. A Split's tail create
                // has no claim to release.
                if change.kind == "create" {
                    let unclaimed = Intent::Create {
                        uid: uid.to_owned(),
                        claimed: false,
                    };
                    lock(store).set_intent_checked(change.id, &unclaimed.to_stored().1)?;
                }
                Ok(Outcome::at(
                    OutcomeKind::Conflict(pending::rejected(412)),
                    revision,
                ))
            }
            Err(err) => settle_failure(err, revision),
        }
    }

    fn push_edit(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intent: &Intent,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let url = resource_url_for(creds, calendar, &change.target.href)?;
        // What the attempts that may have landed replaced.
        let mut earlier = change.replaced.clone();
        for _ in 0..REPLAYS {
            let before = lock(store).server_copy(calendar.id, &change.target.href)?;
            let before_etag = before.as_ref().and_then(|row| row.etag.clone());
            let before_version = before.as_ref().map(|row| row.version);
            let before_raw = before.map(|row| row.raw);
            let (fresh, mut event) = match self.fetch_fresh(creds, &url)? {
                Fresh::Present(fetched) => {
                    let FetchedEvent { fresh, event } = *fetched;
                    (fresh, event)
                }
                Fresh::Gone => {
                    // Settled atomically: only when the row still carries
                    // the ETag this fetch started from and the change
                    // still stands at this revision — a delayed 404
                    // landing after a concurrent push stored a newer
                    // copy stands down instead of recording anything.
                    let settled = lock(store).settle_gone(
                        change.id,
                        change.revision,
                        calendar.id,
                        &change.target.href,
                        before_etag.as_deref(),
                        before_raw.as_deref(),
                        before_version,
                        None,
                        intent.is_reply(),
                    )?;
                    if !settled {
                        return Ok(Outcome::at(OutcomeKind::Discarded, change.revision));
                    }
                    return Ok(if intent.is_reply() {
                        // A cancelled or deleted Invitation needs no
                        // answer: the Reply drops silently, its deletion
                        // already recorded by the settlement above.
                        Outcome::at(OutcomeKind::Pushed, change.revision)
                    } else {
                        Outcome::at(
                            OutcomeKind::Conflict(pending::EVENT_GONE.into()),
                            change.revision,
                        )
                    });
                }
                Fresh::Unreadable => {
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::UNREADABLE_COPY.into()),
                        change.revision,
                    ));
                }
                Fresh::Unavailable => {
                    return Ok(Outcome::at(OutcomeKind::RetryLater, change.revision));
                }
            };
            // The fresh copy stands in the store whatever happens next:
            // the local view replays this intent over it until it lands.
            lock(store).record_server_copy_keeping_delete(
                calendar.id,
                &change.target.href,
                fresh.etag.as_deref(),
                &fresh.raw,
                None,
            )?;
            let me = lock(store).user_addresses(calendar.id)?;
            // Another Event at this href is the replay's to refuse: whose it is
            // says nothing about the one the user changed.
            if !intent.is_reply()
                && !intent.only_reminders()
                && !event.replaced_for(intent.changes())
                && (event.organized_by_another(&me)
                    || event.invites_for_another(intent.changes(), &me))
            {
                return Ok(Outcome::at(
                    OutcomeKind::Conflict(pending::READ_ONLY.into()),
                    change.revision,
                ));
            }
            // A cancelled Invitation needs no answer: the Reply drops
            // silently, as a deleted one's does.
            if intent.is_reply() && event.occurrence_cancelled(&change.target.recurrence_id) {
                // Amended meanwhile: the newer answer gets its own push.
                let kind = if lock(store).remove_change_at_revision(change.id, change.revision)? {
                    OutcomeKind::Pushed
                } else {
                    OutcomeKind::Discarded
                };
                return Ok(Outcome::at(kind, change.revision));
            }
            let was = event.clone();
            // An edit that can't apply over the fresh copy must not PUT
            // that copy unchanged: it is the user's Conflict to settle.
            if let Err(err) = intent.replay_over(&mut event) {
                // A Reply whose attendee left the Invitation has nothing to
                // answer, and one whose href now holds another Invitation
                // (a reused resource path) must not answer a stranger:
                // both drop silently, as a deleted Invitation's Reply is
                // dropped (decision #9).
                if intent.is_reply()
                    && matches!(
                        &err,
                        crate::intent::ReplayError::Replaced
                            | crate::intent::ReplayError::Edit(EditError::AttendeeGone)
                    )
                {
                    lock(store).remove_change_at_revision(change.id, change.revision)?;
                    return Ok(Outcome::at(OutcomeKind::Pushed, change.revision));
                }
                use crate::ical::SplitError;
                let reason: String = match &err {
                    crate::intent::ReplayError::Replaced => pending::EVENT_GONE.into(),
                    crate::intent::ReplayError::Clash => pending::UNDO_CLASH.into(),
                    crate::intent::ReplayError::Split(split) => match split {
                        SplitError::CutGone | SplitError::NotSeries => {
                            pending::OCCURRENCE_GONE.into()
                        }
                        SplitError::BadCut => pending::UNREADABLE_INTENT.into(),
                        SplitError::UnresolvedZone => pending::UNREADABLE_COPY.into(),
                    },
                    crate::intent::ReplayError::Edit(edit_err) => match edit_err {
                        EditError::AttendeeGone | EditError::OccurrenceGone => {
                            pending::OCCURRENCE_GONE.into()
                        }
                        EditError::NotTimed
                        | EditError::NotSeries
                        | EditError::UnrepresentableSeriesStart
                        | EditError::SeriesKindChange
                        | EditError::BadRecurrence
                        | EditError::RecurrenceBeforeStart
                        | EditError::RecurrenceOnOccurrence
                        | EditError::UnsupportedRuleShift => pending::EDIT_NO_LONGER_APPLIES.into(),
                    },
                };
                return Ok(Outcome::at(OutcomeKind::Conflict(reason), change.revision));
            }
            // Every restored field already reads as it should: an earlier
            // attempt landed, or somebody else put it back.
            if matches!(&intent, Intent::Restore { patch, .. } if patch.stands_in(&was)) {
                lock(store).remove_change_at_revision(change.id, change.revision)?;
                return Ok(Outcome::at(OutcomeKind::Pushed, change.revision));
            }
            if fresh.etag.is_none() {
                // No validator, no safe PUT: without If-Match a server
                // edit between this fetch and the write would be
                // overwritten blind. Keep the intent for a later sync.
                return Ok(Outcome::at(OutcomeKind::NoValidator, change.revision));
            }
            // What this write replaces, for an Undo of it: after a lost
            // answer the server no longer says. A field that already holds
            // what an earlier attempt wrote is that attempt having landed,
            // so what it replaced there still stands.
            let mut replaced = Patch::between(&was, &event);
            if let Some(Replaced::Fields(earlier)) = &earlier {
                replaced = replaced.resuming(earlier, &was);
            }
            if !intent.is_reply()
                && !lock(store).note_replaced(
                    change.id,
                    change.revision,
                    &Replaced::Fields(replaced.clone()),
                )?
            {
                return Ok(Outcome::at(OutcomeKind::Discarded, change.revision));
            }
            wrote.set(true);
            // A resend asks the server to send the REPLY again even though
            // the answer is unchanged: the parameter rides on the wire copy
            // only, never on the Event itself (RFC 6638 §3.2.7, §7.2).
            let resend = intent.is_resend();
            let body = if resend {
                let mut wire = event.clone();
                if !wire.force_send_reply(&change.target.recurrence_id) {
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::REPLY_NOT_RESENT.into()),
                        change.revision,
                    ));
                }
                wire.to_bytes()
            } else {
                event.to_bytes()
            };
            let written = self.write_resource(creds, &url, &body, fresh.etag.as_deref());
            // Refused: what the server holds from now on is not this write's
            // doing, only maybe that of an earlier attempt.
            if written.as_ref().is_err_and(refuses) {
                match &mut earlier {
                    None => lock(store).forget_replaced(change.id, change.revision)?,
                    Some(replaced) => {
                        if let Replaced::Fields(patch) = replaced {
                            *patch = patch.unless_overtaken(&was);
                        }
                        lock(store).note_replaced(change.id, change.revision, replaced)?;
                    }
                }
            }
            match written {
                Ok(stored) => {
                    // SCHEDULE-FORCE-SEND is a delivery instruction, never part
                    // of the canonical copy: a server that echoes it back does
                    // not get it stored (RFC 6638 §7.2).
                    let wrote_it = stored.is_what_the_put_wrote();
                    let mut raw = stored.raw;
                    if let Ok(mut copy) = parse_fresh(&raw)
                        && copy.strip_schedule_force_send()
                    {
                        raw = copy.to_bytes();
                    }
                    lock(store).record_server_copy_keeping_delete(
                        calendar.id,
                        &change.target.href,
                        stored.etag.as_deref(),
                        &raw,
                        None,
                    )?;
                    // An unconfirmed (receipt-chain) write settles only
                    // when the read-back actually carries the edit;
                    // otherwise it may be the pre-write copy and the
                    // intent stays queued for a later sync.
                    if intent.is_reply() {
                        let persisted = reply_persisted(&raw, intent, &change.target.recurrence_id);
                        // The learned flag (decision #22) reads parsed
                        // parameters, and only from a body that tells us
                        // something: a verified answer, or one carrying a
                        // status. Never from an unverified body that lacks it.
                        let status_written =
                            parse_fresh(&raw).is_ok_and(|copy| copy.has_schedule_status());
                        if persisted || status_written {
                            lock(store).set_account_schedule_status_written(
                                creds.account,
                                status_written,
                            )?;
                        }
                        // A 2xx alone is not enough for a Reply: the answer
                        // must show in the read-back, or it failed (Retry),
                        // never a silent "sent". A receipt-chain answer may
                        // just be the pre-write copy, so it stays queued.
                        if !persisted {
                            if !stored.confirmed {
                                return Ok(Outcome::at(OutcomeKind::RetryLater, change.revision));
                            }
                            return Ok(Outcome::at(
                                OutcomeKind::Conflict(pending::REPLY_NOT_STORED.into()),
                                change.revision,
                            ));
                        }
                        // A stored answer settles a resend only when the
                        // server left a new delivery attempt: the same
                        // failure back means SCHEDULE-FORCE-SEND was not
                        // honoured, and pretending it was sent would be the
                        // silent settle this Retry exists to avoid.
                        if resend {
                            let status = parse_fresh(&raw).ok().and_then(|copy| {
                                let written = copy.written_recurrence(&change.target.recurrence_id);
                                copy.people(&written)
                                    .organizer
                                    .and_then(|organizer| organizer.schedule_status)
                            });
                            if !resend_delivered(status.as_deref()) {
                                // An unconfirmed write's read-back may be the
                                // pre-write copy: no verdict yet, try later.
                                if !stored.confirmed {
                                    return Ok(Outcome::at(
                                        OutcomeKind::RetryLater,
                                        change.revision,
                                    ));
                                }
                                return Ok(Outcome::at(
                                    OutcomeKind::Conflict(pending::REPLY_NOT_RESENT.into()),
                                    change.revision,
                                ));
                            }
                        }
                        lock(store).remove_change_at_revision(change.id, change.revision)?;
                        return Ok(Outcome::at(OutcomeKind::Pushed, change.revision));
                    }
                    // Settle only on what we actually wrote: the
                    // read-back, canonicalized by a parse round-trip
                    // on both sides, must equal the bytes sent. Field
                    // inference cannot tell a rightly applied edit
                    // from a coincidentally matching Primary with
                    // stale components.
                    let settled = stored.confirmed
                        || parse_fresh(&raw).is_ok_and(|read_back| {
                            parse_fresh(&event.to_bytes()).is_ok_and(|written| {
                                // Its scheduling marks are the server's
                                // to rewrite, and prove nothing here.
                                written.bytes_without_delivery()
                                    == read_back.bytes_without_delivery()
                            })
                        });
                    if !settled {
                        return Ok(Outcome::at(OutcomeKind::RetryLater, change.revision));
                    }
                    // As for a Reply: without a new delivery attempt on the
                    // stored copy, the Invitation was not sent again.
                    if let Some((recurrence_id, resent)) = intent.resent_invitations()
                        && !parse_fresh(&raw).is_ok_and(|copy| {
                            // The server may spell the RECURRENCE-ID its own way.
                            let people = copy.people(&copy.written_recurrence(recurrence_id));
                            resent.iter().all(|address| {
                                people
                                    .attendees
                                    .iter()
                                    .find(|one| one.email().eq_ignore_ascii_case(address))
                                    .is_some_and(|one| {
                                        resend_delivered(one.schedule_status.as_deref())
                                    })
                            })
                        })
                    {
                        // An unconfirmed write's read-back may be the
                        // pre-write copy: no verdict yet, try later.
                        if !stored.confirmed {
                            return Ok(Outcome::at(OutcomeKind::RetryLater, change.revision));
                        }
                        return Ok(Outcome::at(
                            OutcomeKind::Conflict(pending::INVITATION_NOT_RESENT.into()),
                            change.revision,
                        ));
                    }
                    // The server may spell what it was sent its own way, and
                    // an Undo compares with that - but only a read-back no
                    // later edit can have touched says so.
                    if wrote_it && let Ok(landed) = parse_fresh(&raw) {
                        lock(store).note_replaced(
                            change.id,
                            change.revision,
                            &Replaced::Fields(replaced.landed_as(&landed)),
                        )?;
                    }
                    lock(store).remove_change_at_revision(change.id, change.revision)?;
                    return Ok(Outcome::at(OutcomeKind::Pushed, change.revision));
                }
                Err(SyncError::PreconditionFailed) | Err(SyncError::NotFound) => continue,
                // A resource-specific refusal of a Reply (RFC 6638 §3.2.4.4)
                // is that Reply's failure, not the Calendar losing write
                // access: reverting every other change there would be wrong.
                Err(SyncError::Forbidden) if intent.is_reply() => {
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::REPLY_REFUSED.into()),
                        change.revision,
                    ));
                }
                Err(err) => return settle_failure(err, change.revision),
            }
        }
        Ok(Outcome::at(OutcomeKind::RetryLater, change.revision))
    }

    /// Deletes the copy an interrupted Move made at `url`, if nobody changed
    /// it since. Whether none is left.
    fn clear_own_copy(
        &self,
        creds: &Credentials,
        url: &Url,
        change: &PendingChange,
    ) -> Result<bool, SyncError> {
        let Some(copy) = self.read_resource(creds, url)? else {
            return Ok(true);
        };
        let ours = matches!(&change.replaced, Some(Replaced::Moved { after, .. })
        if parse_fresh(after.as_bytes()).is_ok_and(|sent| {
            parse_fresh(&copy.raw).is_ok_and(|there| there.same_content(&sent))
        }));
        if !ours || copy.etag.is_none() {
            return Ok(false);
        }
        match self.delete_resource(creds, url, copy.etag.as_deref()) {
            Ok(DeleteConfirmation::Confirmed) | Err(SyncError::NotFound) => Ok(true),
            Ok(DeleteConfirmation::Uncertain(_))
            | Err(SyncError::PreconditionFailed | SyncError::Rejected(_) | SyncError::Forbidden) => {
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }

    /// Pushes a cross-Calendar Move ("Move to calendar …"): create the
    /// Event in the target Calendar first, then delete the source —
    /// never the other way round, so a crash between the legs leaves a
    /// duplicate to settle, never a lost Event. The create leg is
    /// claimed in the intent before its PUT is sent (split phases,
    /// reused): once attempted, the move cannot be discarded back,
    /// because the target copy may already stand on the server. The
    /// move's edit replays over the freshest source copy, and the
    /// ETag that copy was read at is persisted with the confirmed
    /// phase, so a retried delete leg verifies against the version
    /// actually copied — not the one from queue time.
    #[allow(clippy::too_many_arguments)]
    fn push_move(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intent: &Intent,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let Intent::Move {
            calendar_id,
            href: target_href,
            changes: move_changes,
            uid,
            phase: start_phase,
            base_etag,
            await_create,
            back,
        } = intent
        else {
            unreachable!("push_move is only called for a Move intent")
        };
        let mut revision = change.revision;
        // A chained Move (A->B->C) waits until the earlier Move has
        // created its source in B: pushing it first would replay over
        // B's stale or absent copy and lose server edits to A.
        {
            let store = lock(store);
            let source_pending = store.pending_changes()?.iter().any(|other| {
                other.id != change.id
                    && matches!(
                        Intent::from_stored(&other.kind, &other.intent),
                        Some(Intent::Move {
                            calendar_id: from,
                            href: to,
                            ..
                        }) if from == calendar.id.raw() && to.as_str() == change.target.href.as_str()
                    )
            });
            // Until the upstream Move settles entirely (not just its
            // create leg): deleting this destination while the
            // upstream source-delete is outstanding would let the
            // upstream retry recreate it afterwards.
            if source_pending {
                return Ok(Outcome::at(OutcomeKind::RetryLater, revision));
            }
        }
        let target_calendar = match lock(store).calendar(CalendarId::from_raw(*calendar_id))? {
            Some(target) => target,
            None => {
                return Ok(Outcome::at(
                    OutcomeKind::Conflict(pending::EVENT_GONE.into()),
                    revision,
                ));
            }
        };
        // A Disabled destination is dormant: hold the move (phase
        // untouched) until it is re-enabled, like a held source Calendar.
        if target_calendar.disabled {
            return Ok(Outcome::at(OutcomeKind::RetryLater, revision));
        }
        let mut phase = *start_phase;
        // Persists a phase transition (and the delete leg's baseline
        // ETag) at the tracked revision; `None` means the change was
        // discarded or superseded meanwhile.
        let persist = |store: &Mutex<Store>,
                       expect_rev: u32,
                       phase: SplitPhase,
                       etag: &Option<String>|
         -> Result<Option<u32>, SyncError> {
            let move_intent = Intent::Move {
                calendar_id: *calendar_id,
                href: target_href.clone(),
                uid: uid.clone(),
                phase,
                base_etag: etag.clone(),
                await_create: *await_create,
                changes: move_changes.clone(),
                back: back.clone(),
            };
            Ok(lock(store).set_intent_at_revision(
                change.id,
                expect_rev,
                &move_intent.to_stored().1,
            )?)
        };
        // Releases a definitive create-leg outcome's claim, so the move
        // can be discarded again: a rejected target can never land.
        let release = |store: &Mutex<Store>, expect_rev: u32| -> Result<Option<u32>, SyncError> {
            persist(store, expect_rev, SplitPhase::None, base_etag)
        };
        let target_url = resource_url_for(creds, &target_calendar, target_href)?;
        let source_url = resource_url_for(creds, calendar, &change.target.href)?;
        // The source ETag whose bytes the target copy carries, once a
        // create composed them from a fresh read in this push.
        let mut copied_etag: Option<String> = None;
        // Set when the recheck just found the destination gone: the
        // cached server row still in the store is stale, so this pass
        // must not adopt it as landed — it recreates by PUT instead.
        let mut bypass_cached = false;
        // A retry whose earlier pass already found the destination
        // gone (and persisted Attempted) re-derives the bypass from
        // the missing cached row instead of trapping on the guard.
        if *start_phase == SplitPhase::Attempted
            && lock(store)
                .server_copy(target_calendar.id, target_href)?
                .is_none()
        {
            bypass_cached = true;
        }
        // Create leg, re-entered only if a confirmed destination turns
        // out to have been removed by someone else meanwhile.
        // The recheck runs once per push, on a Confirmed retry and on
        // an Attempted entry alike: deriving the bypass from the live
        // destination read (not in-memory state) keeps it correct
        // across retries whose source read failed in between.
        let mut rechecked = false;
        loop {
            if !rechecked
                && (phase == SplitPhase::Confirmed || *start_phase == SplitPhase::Attempted)
            {
                rechecked = true;
                // Recheck the destination before trusting any cached
                // row or deleting the source: a target removed
                // meanwhile must be recreated, or a target that did
                // land must not be adopted blindly.
                match self.read_resource(creds, &target_url) {
                    Ok(Some(stored))
                        if EventResource::parse(&stored.raw)
                            .is_ok_and(|event| event.uid() == uid.as_str()) =>
                    {
                        if phase == SplitPhase::Confirmed {
                            break;
                        }
                    }
                    Ok(_) => {
                        if phase == SplitPhase::Confirmed {
                            match persist(store, revision, SplitPhase::Attempted, base_etag)? {
                                Some(rev) => revision = rev,
                                None => return Ok(Outcome::at(OutcomeKind::Discarded, revision)),
                            }
                            phase = SplitPhase::Attempted;
                        }
                        bypass_cached = true;
                        continue;
                    }
                    Err(err) => return settle_failure(err, revision),
                }
            }
            let row = lock(store).server_copy(target_calendar.id, target_href)?;
            let landed = !bypass_cached
                && row.as_ref().is_some_and(|row| {
                    !row.local
                        && EventResource::parse(&row.raw)
                            .is_ok_and(|event| event.uid() == uid.as_str())
                });
            if landed {
                match persist(store, revision, SplitPhase::Confirmed, base_etag)? {
                    Some(rev) => {
                        revision = rev;
                        phase = SplitPhase::Confirmed;
                    }
                    None => return Ok(Outcome::at(OutcomeKind::Discarded, revision)),
                }
                break;
            }
            // On the bypass pass the cached destination row may have
            // been purged by the deletion's sync: there is nothing to
            // require locally — the source read below is the payload,
            // validated before any PUT. Without the bypass, a missing
            // row is simply gone.
            if !bypass_cached {
                let Some(row) = &row else {
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::EVENT_GONE.into()),
                        revision,
                    ));
                };
                if !row.local {
                    // A foreign Event stands at the target href.
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::MOVE_TARGET_TAKEN.into()),
                        revision,
                    ));
                }
            }
            // Replay the move's edit over the freshest source copy
            // (ADR 0005): server-side edits since the move was queued
            // ride into the target instead of racing the delete leg. A
            // source that has none on the server (still owing its first
            // PUT, or cancelled away when the move was queued) creates
            // from the stored row. The phase is claimed only now,
            // after the read: an unreadable source (401, outage) must
            // not trap the move in Attempted.
            let me = lock(store).user_addresses(calendar.id)?;
            let mut replaced = None;
            let put_raw = match self.read_resource(creds, &source_url) {
                Ok(Some(fresh)) => {
                    copied_etag = fresh.etag.clone();
                    match EventResource::parse(&fresh.raw) {
                        Ok(fresh_event) if fresh_event.uid() != uid.as_str() => {
                            // The source href holds another Event now:
                            // reject before any PUT leaves a stray copy.
                            if phase == SplitPhase::Attempted
                                && let Some(rev) = release(store, revision)?
                            {
                                revision = rev;
                            }
                            return Ok(Outcome::at(
                                OutcomeKind::Conflict(pending::EDIT_NO_LONGER_APPLIES.into()),
                                revision,
                            ));
                        }
                        Ok(fresh_event) if fresh_event.organizer_with_attendees() => {
                            // The Event became a Meeting on the server
                            // after queueing. Another organizer's is not
                            // the user's to change, and one of their own
                            // can't move (ADR 0024): leave it untouched.
                            let reason = if fresh_event.organized_by_another(&me) {
                                pending::READ_ONLY
                            } else {
                                pending::MEETING_CANNOT_MOVE
                            };
                            if phase == SplitPhase::Attempted
                                && let Some(rev) = release(store, revision)?
                            {
                                revision = rev;
                            }
                            return Ok(Outcome::at(OutcomeKind::Conflict(reason.into()), revision));
                        }
                        Ok(mut fresh_event) => {
                            let was = fresh_event.clone();
                            let changed = back.as_ref().is_some_and(|back| {
                                !parse_fresh(back.expected.as_bytes())
                                    .is_ok_and(|expected| expected.same_content(&was))
                                    || back.patch.apply(&mut fresh_event).is_err()
                            });
                            if changed {
                                // Released only without a copy an earlier
                                // attempt left: a discard would orphan it.
                                if phase == SplitPhase::Attempted {
                                    wrote.set(true);
                                    match self.clear_own_copy(creds, &target_url, change) {
                                        Ok(true) => {
                                            if let Some(rev) = release(store, revision)? {
                                                revision = rev;
                                            }
                                        }
                                        Ok(false) => {}
                                        Err(err) => return settle_failure(err, revision),
                                    }
                                }
                                return Ok(Outcome::at(
                                    OutcomeKind::Conflict(pending::UNDO_CLASH.into()),
                                    revision,
                                ));
                            }
                            if let Some(changes) = move_changes
                                && fresh_event
                                    .try_apply(&crate::ical::Edit::Update(changes.clone()))
                                    .is_err()
                            {
                                if phase == SplitPhase::Attempted && bypass_cached {
                                    match release(store, revision)? {
                                        Some(rev) => revision = rev,
                                        None => {
                                            return Ok(Outcome::at(
                                                OutcomeKind::Discarded,
                                                revision,
                                            ));
                                        }
                                    }
                                }
                                return Ok(Outcome::at(
                                    OutcomeKind::Conflict(pending::EDIT_NO_LONGER_APPLIES.into()),
                                    revision,
                                ));
                            }
                            replaced = Some(Patch::between(&was, &fresh_event));
                            fresh_event.to_bytes()
                        }
                        Err(_) => {
                            if phase == SplitPhase::Attempted
                                && let Some(rev) = release(store, revision)?
                            {
                                revision = rev;
                            }
                            return Ok(Outcome::at(
                                OutcomeKind::Conflict(pending::UNREADABLE_COPY.into()),
                                revision,
                            ));
                        }
                    }
                }
                // An Undo's source was on the server, so somebody deleted the
                // Event: it is not brought back from what tca remembers.
                Ok(None) => match row.as_ref().filter(|_| back.is_none()) {
                    Some(row) => row.raw.clone(),
                    None => {
                        // No cached preview and no live source. A
                        // destination write whose response was lost may
                        // still have landed: check before releasing the
                        // claim, or a discard could orphan that copy.
                        match self.read_resource(creds, &target_url) {
                            Ok(Some(stored))
                                if EventResource::parse(&stored.raw)
                                    .is_ok_and(|event| event.uid() == uid.as_str()) =>
                            {
                                match persist(store, revision, SplitPhase::Confirmed, base_etag)? {
                                    Some(rev) => revision = rev,
                                    None => {
                                        return Ok(Outcome::at(OutcomeKind::Discarded, revision));
                                    }
                                }
                                phase = SplitPhase::Confirmed;
                                break;
                            }
                            Ok(_) => {
                                if phase == SplitPhase::Attempted
                                    && let Some(rev) = release(store, revision)?
                                {
                                    revision = rev;
                                }
                                return Ok(Outcome::at(
                                    OutcomeKind::Conflict(pending::EVENT_GONE.into()),
                                    revision,
                                ));
                            }
                            Err(err) => return settle_failure(err, revision),
                        }
                    }
                },
                Err(err) => return settle_failure(err, revision),
            };
            if phase == SplitPhase::None {
                match persist(store, revision, SplitPhase::Attempted, base_etag)? {
                    Some(rev) => revision = rev,
                    None => return Ok(Outcome::at(OutcomeKind::Discarded, revision)),
                }
            }
            // What the Move changes along the way, for an Undo of it.
            let moved = |raw: &[u8]| {
                replaced.as_ref().map(|patch: &Patch| Replaced::Moved {
                    patch: parse_fresh(raw)
                        .map_or_else(|_| patch.clone(), |landed| patch.landed_as(&landed)),
                    after: String::from_utf8_lossy(raw).into_owned(),
                })
            };
            if let Some(moved) = moved(&put_raw)
                && !lock(store).note_replaced(change.id, revision, &moved)?
            {
                return Ok(Outcome::at(OutcomeKind::Discarded, revision));
            }
            let confirmed_etag = copied_etag.clone().or_else(|| base_etag.clone());
            wrote.set(true);
            match self.create_resource(creds, &target_url, &put_raw) {
                Ok(stored) => {
                    let landed_uid = EventResource::parse(&stored.raw)
                        .map(|event| event.uid().to_owned())
                        .unwrap_or_default();
                    if landed_uid != *uid {
                        // Release the claim: the PUT definitively did
                        // not land ours at this href.
                        match release(store, revision)? {
                            Some(rev) => revision = rev,
                            None => return Ok(Outcome::at(OutcomeKind::Discarded, revision)),
                        }
                        return Ok(Outcome::at(
                            OutcomeKind::Conflict(pending::MOVE_TARGET_TAKEN.into()),
                            revision,
                        ));
                    }
                    // Attributable only when the PUT's own ETag matches
                    // the read-back's: no intervening write changed it.
                    let verified = match (&stored.put_etag, &stored.etag) {
                        (Some(put), Some(get)) if put == get => Some(put.as_str()),
                        _ => None,
                    };
                    lock(store).record_server_copy_keeping_delete(
                        target_calendar.id,
                        target_href,
                        stored.etag.as_deref(),
                        &stored.raw,
                        // The PUT's own validator settles a Delete queued
                        // on the destination while the Move was pending.
                        verified,
                    )?;
                    let landed = if verified.is_some() {
                        &stored.raw
                    } else {
                        &put_raw
                    };
                    if let Some(moved) = moved(landed) {
                        lock(store).note_landed(change.id, revision, &moved)?;
                    }
                    match persist(store, revision, SplitPhase::Confirmed, &confirmed_etag)? {
                        Some(rev) => revision = rev,
                        None => return Ok(Outcome::at(OutcomeKind::Discarded, revision)),
                    }
                    phase = SplitPhase::Confirmed;
                }
                Err(SyncError::AlreadyExists) => {
                    // Maybe a lost response landed it: adopt only the
                    // very bytes this push meant to copy. An older
                    // landed version must not be treated as the source
                    // version about to be deleted.
                    match self.read_resource(creds, &target_url) {
                        Ok(Some(stored))
                            if EventResource::parse(&stored.raw).is_ok_and(|landed| {
                                EventResource::parse(&put_raw)
                                    .is_ok_and(|intended| landed.same_components(&intended))
                            }) =>
                        {
                            lock(store).record_server_copy_keeping_delete(
                                target_calendar.id,
                                target_href,
                                stored.etag.as_deref(),
                                &stored.raw,
                                // An adopted copy's ETag is no write's
                                // validator: it never settles a Delete
                                // queued on the destination.
                                None,
                            )?;
                            if let Some(moved) = moved(&stored.raw) {
                                lock(store).note_landed(change.id, revision, &moved)?;
                            }
                            match persist(store, revision, SplitPhase::Confirmed, &confirmed_etag)?
                            {
                                Some(rev) => revision = rev,
                                None => return Ok(Outcome::at(OutcomeKind::Discarded, revision)),
                            }
                            phase = SplitPhase::Confirmed;
                        }
                        Ok(_other) => {
                            match release(store, revision)? {
                                Some(rev) => revision = rev,
                                None => return Ok(Outcome::at(OutcomeKind::Discarded, revision)),
                            }
                            return Ok(Outcome::at(
                                OutcomeKind::Conflict(pending::EDIT_NO_LONGER_APPLIES.into()),
                                revision,
                            ));
                        }
                        Err(err) => return settle_failure(err, revision),
                    }
                }
                Err(err) => {
                    // A refusal from the *target* Calendar is this
                    // Move's Conflict, never the source Calendar's
                    // read-only outcome (which would revert the
                    // source's unrelated queued work).
                    let kind = settle_failure(err, revision)?.kind;
                    let (kind, definitive) = match kind {
                        OutcomeKind::ReadOnlyCalendar => {
                            (OutcomeKind::Conflict(pending::READ_ONLY.into()), true)
                        }
                        other => {
                            let definitive = matches!(
                                other,
                                OutcomeKind::Conflict(_) | OutcomeKind::ReadOnlyCalendar
                            );
                            (other, definitive)
                        }
                    };
                    if definitive {
                        match release(store, revision)? {
                            Some(rev) => revision = rev,
                            None => return Ok(Outcome::at(OutcomeKind::Discarded, revision)),
                        }
                    }
                    return Ok(Outcome::at(kind, revision));
                }
            }
            break;
        }
        let _ = phase;
        // Delete leg: the source copy is deleted only against the ETag
        // the moved bytes were copied at, as for any Delete.
        let source = lock(store).server_copy(calendar.id, &change.target.href)?;
        match source {
            None => {
                // The source was a local-only row cancelled when the
                // move was queued: nothing stands on the server to
                // delete, and the target copy above is the Event now.
                lock(store).remove_change_at_revision(change.id, revision)?;
                Ok(Outcome::at(OutcomeKind::Pushed, revision))
            }
            Some(row) if row.local && *await_create => {
                // The source's own Create lands earlier in this push
                // (changes go in queue order); until it does, wait.
                Ok(Outcome::at(OutcomeKind::RetryLater, revision))
            }
            Some(row) if row.local => {
                // A local-only source cancelled when the move was
                // queued: nothing of it stands on the server, and the
                // target copy above is the Event now. (Its tombstone
                // row stays as the Move's anchor until settlement
                // purges it.)
                lock(store).remove_change_at_revision(change.id, revision)?;
                Ok(Outcome::at(OutcomeKind::Pushed, revision))
            }
            Some(row) => match self.read_resource(creds, &source_url) {
                Ok(Some(fresh)) => {
                    // A source that owed its first PUT when the move was
                    // queued is verified against the copy that PUT
                    // recorded, not a baseline from queue time.
                    // The persisted baseline is the copied version's
                    // ETag; the cached Create ETag is only a fallback
                    // before confirmation, never a substitute after it.
                    let cached_fallback = (*await_create && *start_phase != SplitPhase::Confirmed)
                        .then_some(row.etag.as_ref())
                        .flatten();
                    let baseline = copied_etag
                        .as_ref()
                        .or(base_etag.as_ref())
                        .or(cached_fallback);
                    let verified = matches!((baseline, &fresh.etag), (Some(a), Some(b)) if a == b);
                    if !verified {
                        return Ok(Outcome::at(
                            OutcomeKind::Conflict(pending::DELETE_RACES_EDIT.into()),
                            revision,
                        ));
                    }
                    wrote.set(true);
                    match self.delete_resource(creds, &source_url, fresh.etag.as_deref()) {
                        Ok(DeleteConfirmation::Uncertain(effective)) => {
                            match self.read_resource(creds, &effective) {
                                Ok(None) => {
                                    let _ = lock(store).record_server_deletion_if_server(
                                        calendar.id,
                                        &change.target.href,
                                    )?;
                                    lock(store).remove_change_at_revision(change.id, revision)?;
                                    Ok(Outcome::at(OutcomeKind::Pushed, revision))
                                }
                                Ok(Some(_)) => Ok(Outcome::at(OutcomeKind::RetryLater, revision)),
                                Err(err) => settle_failure(err, revision),
                            }
                        }
                        Ok(DeleteConfirmation::Confirmed) => {
                            lock(store).record_server_deletion(calendar.id, &change.target.href)?;
                            lock(store).remove_change_at_revision(change.id, revision)?;
                            Ok(Outcome::at(OutcomeKind::Pushed, revision))
                        }
                        Err(SyncError::NotFound) => {
                            lock(store).record_server_deletion(calendar.id, &change.target.href)?;
                            lock(store).remove_change_at_revision(change.id, revision)?;
                            Ok(Outcome::at(OutcomeKind::Pushed, revision))
                        }
                        Err(err) => settle_failure(err, revision),
                    }
                }
                Ok(None) => {
                    let _ = lock(store)
                        .record_server_deletion_if_server(calendar.id, &change.target.href)?;
                    lock(store).remove_change_at_revision(change.id, revision)?;
                    Ok(Outcome::at(OutcomeKind::Pushed, revision))
                }
                Err(err) => settle_failure(err, revision),
            },
        }
    }

    fn push_create(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intended_uid: &str,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let row = lock(store).server_copy(calendar.id, &change.target.href)?;
        let Some(row) = row else {
            return Ok(Outcome::at(
                OutcomeKind::Conflict(pending::EVENT_GONE.into()),
                change.revision,
            ));
        };
        if !row.local {
            // A server copy stands at this href: proof of landing only
            // when it is the Event this intent meant to create — any
            // stored copy, ETag or not, is never proof by itself.
            let landed_uid = EventResource::parse(&row.raw)
                .map(|event| event.uid().to_owned())
                .unwrap_or_default();
            if landed_uid == intended_uid && !intended_uid.is_empty() {
                lock(store).remove_change_at_revision(change.id, change.revision)?;
                return Ok(Outcome::at(OutcomeKind::Pushed, change.revision));
            }
            return Ok(Outcome::at(
                OutcomeKind::Conflict(pending::rejected(412)),
                change.revision,
            ));
        }
        let url = resource_url_for(creds, calendar, &change.target.href)?;
        // Claim before sending: `claimed` is persisted in the intent
        // itself (retry bookkeeping like attempts can be reset later),
        // so a delete racing this push sees a claimed Create whose PUT
        // is already on the wire instead of cancelling its row. The
        // claim is checked: a discard that removed the intent meanwhile
        // stops the push here, before anything is sent. Attempts stay
        // counted once, by the failure path in push_calendar.
        let claimed = Intent::Create {
            uid: intended_uid.to_string(),
            claimed: true,
        };
        if !lock(store).set_intent_checked(change.id, &claimed.to_stored().1)? {
            return Ok(Outcome::at(OutcomeKind::Discarded, change.revision));
        }
        wrote.set(true);
        match self.create_resource(creds, &url, &row.raw) {
            Ok(stored) => {
                // Verify the read-back is still this Event before its
                // bytes replace the local row or the intent settles:
                // a foreign UID there is a collision, not a landing.
                let landed_uid = EventResource::parse(&stored.raw)
                    .map(|event| event.uid().to_owned())
                    .unwrap_or_default();
                if landed_uid != intended_uid || intended_uid.is_empty() {
                    // A foreign Event stands at this href: this PUT
                    // definitively did not land ours, so the claim
                    // that protected the in-flight write is released
                    // — otherwise the Conflicted Create could neither
                    // be discarded nor safely queued a Delete (that
                    // would delete the foreign Event). The local row
                    // stays put for the user to discard or restore.
                    release_create(store, change, intended_uid)?;
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::rejected(412)),
                        change.revision,
                    ));
                }
                // Attributable only when the PUT's own ETag matches the
                // read-back's: no intervening write changed it.
                let verified = match (&stored.put_etag, &stored.etag) {
                    (Some(put), Some(get)) if put == get => Some(put.as_str()),
                    _ => None,
                };
                lock(store).record_server_copy_keeping_delete(
                    calendar.id,
                    &change.target.href,
                    stored.etag.as_deref(),
                    &stored.raw,
                    verified,
                )?;
                // As the server spells it: an Undo compares with that. Not
                // if another client may have written it, whose Event an Undo
                // must not delete.
                if verified.is_some() {
                    lock(store).note_replaced(
                        change.id,
                        change.revision,
                        &Replaced::Event(String::from_utf8_lossy(&stored.raw).into_owned()),
                    )?;
                }
                lock(store).remove_change_at_revision(change.id, change.revision)?;
                Ok(Outcome::at(OutcomeKind::Pushed, change.revision))
            }
            Err(SyncError::AlreadyExists) => self.adopt_if_landed(
                store,
                creds,
                &url,
                &change.target.href,
                intended_uid,
                change,
                change.revision,
            ),
            // The Calendar already has an Event with this UID.
            Err(SyncError::Rejected(409)) => {
                self.adopt_if_back(store, creds, calendar, change, intended_uid, &row.raw)
            }
            Err(err) => settle_failure(err, change.revision),
        }
    }

    /// A create refused because its UID is taken: a restored Event is done
    /// when the one that is live reads the same. Any other holder of the UID,
    /// or none to be found, is the user's Conflict.
    fn adopt_if_back(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        uid: &str,
        raw: &[u8],
    ) -> Result<Outcome, SyncError> {
        let refused = || {
            Ok(Outcome::at(
                OutcomeKind::Conflict(pending::rejected(409)),
                change.revision,
            ))
        };
        let Ok(wanted) = EventResource::parse(raw) else {
            return refused();
        };
        let home = resource_url_for(creds, calendar, &calendar.href)?;
        let found = match self.resources_with_uid(creds, &home, uid) {
            Ok(found) => found,
            Err(err) => return settle_failure(err, change.revision),
        };
        let own = resource_url_for(creds, calendar, &change.target.href)?;
        let mut landed = false;
        for path in found {
            let url = resource_url_for(creds, calendar, &path)?;
            let live = match self.read_resource(creds, &url) {
                Ok(Some(live)) => live,
                Ok(None) => continue,
                Err(err) => return settle_failure(err, change.revision),
            };
            landed |= url == own;
            if parse_fresh(&live.raw).is_ok_and(|event| event.same_content(&wanted)) {
                let settled = lock(store).adopt_restored(
                    change.id,
                    change.revision,
                    &change.target,
                    &path,
                    live.etag.as_deref(),
                    &live.raw,
                )?;
                let kind = if settled {
                    OutcomeKind::Pushed
                } else {
                    OutcomeKind::Discarded
                };
                return Ok(Outcome::at(kind, change.revision));
            }
        }
        // Nothing is at its own place, so no earlier attempt landed either.
        if !landed {
            release_create(store, change, uid)?;
        }
        refused()
    }

    fn push_delete(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intent: &Intent,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let Intent::Delete {
            force,
            base_etag,
            await_create: _,
            theirs,
            expected,
        } = intent
        else {
            unreachable!("push_delete is only called for a Delete intent")
        };
        let Some((current_revision, known_etag)) = delete_as_queued(store, change, base_etag)?
        else {
            return Ok(Outcome::at(OutcomeKind::Discarded, change.revision));
        };
        let url = resource_url_for(creds, calendar, &change.target.href)?;
        for _ in 0..REPLAYS {
            let fresh = match self.read_resource(creds, &url) {
                Ok(Some(fresh)) => fresh,
                // Already gone on the server: the delete has landed,
                // whoever did it.
                Ok(None) => return delete_found_gone(store, calendar, change, current_revision),
                Err(err) => return settle_failure(err, change.revision),
            };
            let refused = match wrong_organizer(store, calendar, *theirs, &fresh.raw)? {
                Some(kind) => Some(kind),
                None => unverified_copy(&fresh, known_etag.as_deref(), expected.as_deref(), *force),
            };
            if let Some(kind) = refused {
                return Ok(Outcome::at(kind, change.revision));
            }
            // The Event as it goes: an Undo brings this one back.
            if !lock(store).note_replaced(
                change.id,
                current_revision,
                &Replaced::Event(String::from_utf8_lossy(&fresh.raw).into_owned()),
            )? {
                return Ok(Outcome::at(OutcomeKind::Discarded, current_revision));
            }
            wrote.set(true);
            match self.delete_resource(creds, &url, fresh.etag.as_deref()) {
                Ok(DeleteConfirmation::Uncertain(effective)) => {
                    // A receipt answered, not the target: read the
                    // target to decide — gone settles the delete,
                    // still-present keeps the intent for a later sync.
                    // The read-back asks the effective URL: redirects
                    // may have moved the resource, and a 404 at the
                    // original href proves nothing about it there.
                    return match self.read_resource(creds, &effective) {
                        Ok(None) => delete_found_gone(store, calendar, change, current_revision),
                        Ok(Some(_)) => Ok(Outcome::at(OutcomeKind::RetryLater, change.revision)),
                        Err(err) => settle_failure(err, change.revision),
                    };
                }
                Ok(DeleteConfirmation::Confirmed) | Err(SyncError::NotFound) => {
                    lock(store).record_server_deletion(calendar.id, &change.target.href)?;
                    lock(store).remove_change_at_revision(change.id, current_revision)?;
                    return Ok(Outcome::at(OutcomeKind::Pushed, current_revision));
                }
                Err(SyncError::PreconditionFailed) if *force => continue,
                Err(SyncError::PreconditionFailed) => {
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::DELETE_RACES_EDIT.into()),
                        change.revision,
                    ));
                }
                Err(err) => return settle_failure(err, change.revision),
            }
        }
        Ok(Outcome::at(OutcomeKind::RetryLater, change.revision))
    }

    /// The Undo of a Split, or its Redo. Both Series are checked before
    /// either is written, and whichever write adds Occurrences goes first.
    /// Each step asks whether it already stands, so a push that lost its
    /// answer picks up where the server is.
    fn push_rejoin(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intent: &Intent,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let Intent::Rejoin {
            uid,
            expected,
            patch,
            href: tail_href,
            tail,
            split,
        } = intent
        else {
            unreachable!("push_rejoin is only called for a Rejoin intent")
        };
        let at = |kind| Ok(Outcome::at(kind, change.revision));
        let url = resource_url_for(creds, calendar, &change.target.href)?;
        let tail_url = resource_url_for(creds, calendar, tail_href)?;
        let Ok(wanted) = parse_fresh(tail.as_bytes()) else {
            return at(OutcomeKind::Conflict(pending::UNREADABLE_INTENT.into()));
        };
        let rejoin = Rejoin {
            store,
            creds,
            calendar,
            change,
            intent,
            uid,
            expected,
            patch,
            tail_href,
            tail,
            split: *split,
            wanted,
            url,
            tail_url,
            me: lock(store).user_addresses(calendar.id)?,
        };
        let mut so_far = RejoinProgress {
            noted: change.replaced.clone(),
            landed: None,
        };
        for _ in 0..REPLAYS {
            let series = match self.rejoin_read(&rejoin, &so_far)? {
                Ok(series) => series,
                Err(kind) => return at(kind),
            };
            let mut sides = rejoin.sides(&series, &so_far);
            let first = so_far.noted.is_none();
            if !rejoin.note(&mut so_far, &sides)? {
                return at(OutcomeKind::Discarded);
            }
            wrote.set(true);
            match self.rejoin_write(&rejoin, &series, &mut so_far, &mut sides, first)? {
                RejoinStep::Done => {}
                RejoinStep::ReadAgain => continue,
                RejoinStep::Stop(outcome) => return Ok(outcome),
            }
            rejoin.note(&mut so_far, &sides)?;
            lock(store).remove_change_at_revision(change.id, change.revision)?;
            return at(OutcomeKind::Pushed);
        }
        at(OutcomeKind::RetryLater)
    }

    /// Reads both Series and checks them before either is written.
    fn rejoin_read(
        &self,
        rejoin: &Rejoin<'_>,
        so_far: &RejoinProgress,
    ) -> Result<Result<RejoinSeries, OutcomeKind>, SyncError> {
        let head = match readable(self.fetch_fresh(rejoin.creds, &rejoin.url)?) {
            Ok(Some(head)) => head,
            Ok(None) => return Ok(Err(OutcomeKind::Conflict(pending::EVENT_GONE.into()))),
            Err(kind) => return Ok(Err(kind)),
        };
        match readable(self.fetch_fresh(rejoin.creds, &rejoin.tail_url)?) {
            Ok(new) => rejoin.judge(head, new, so_far),
            Err(kind) => Ok(Err(kind)),
        }
    }

    /// Writes what does not stand yet, the write that adds Occurrences first.
    /// `first` as long as no attempt wrote anything.
    fn rejoin_write(
        &self,
        rejoin: &Rejoin<'_>,
        series: &RejoinSeries,
        so_far: &mut RejoinProgress,
        sides: &mut RejoinSides,
        first: bool,
    ) -> Result<RejoinStep, SyncError> {
        if rejoin.split && series.new.is_none() {
            let step = self.rejoin_new_series(rejoin, so_far, sides, first)?;
            if !matches!(step, RejoinStep::Done) {
                return Ok(step);
            }
        }
        if !series.head_stands {
            let step = self.rejoin_old_series(rejoin, series, so_far, sides, first)?;
            if !matches!(step, RejoinStep::Done) {
                return Ok(step);
            }
        }
        let Some(new) = series.new.as_ref().filter(|_| !rejoin.split) else {
            return Ok(RejoinStep::Done);
        };
        match self.delete_resource(rejoin.creds, &rejoin.tail_url, new.fresh.etag.as_deref()) {
            Ok(DeleteConfirmation::Confirmed) | Err(SyncError::NotFound) => Ok(RejoinStep::Done),
            // Read again: gone, or changed meanwhile.
            Ok(DeleteConfirmation::Uncertain(_)) | Err(SyncError::PreconditionFailed) => {
                Ok(RejoinStep::ReadAgain)
            }
            Err(err) => rejoin.write_failed(err, false),
        }
    }

    /// Uploads the new Series of a Split that is done again.
    fn rejoin_new_series(
        &self,
        rejoin: &Rejoin<'_>,
        so_far: &mut RejoinProgress,
        sides: &mut RejoinSides,
        first: bool,
    ) -> Result<RejoinStep, SyncError> {
        let written = self.create_resource(rejoin.creds, &rejoin.tail_url, rejoin.tail.as_bytes());
        let stored = match written {
            Ok(stored) => stored,
            // An earlier attempt of it arrived after all.
            Err(SyncError::AlreadyExists) => return Ok(RejoinStep::ReadAgain),
            Err(err) => return rejoin.write_failed(err, first),
        };
        // Something else took its place.
        if !parse_fresh(&stored.raw).is_ok_and(|made| made.uid() == rejoin.wanted.uid()) {
            return Ok(RejoinStep::Stop(Outcome::at(
                OutcomeKind::Conflict(pending::UNDO_CLASH.into()),
                rejoin.change.revision,
            )));
        }
        lock(rejoin.store).record_server_copy_keeping_delete(
            rejoin.calendar.id,
            rejoin.tail_href,
            stored.etag.as_deref(),
            &stored.raw,
            // A Delete that waits for it goes by this one.
            stored
                .put_etag
                .as_deref()
                .filter(|_| stored.is_what_the_put_wrote()),
        )?;
        if stored.is_what_the_put_wrote() {
            sides.new = stored.raw;
            rejoin.note(so_far, sides)?;
        }
        Ok(RejoinStep::Done)
    }

    /// Writes the old Series, with its Occurrences back or cut off again.
    fn rejoin_old_series(
        &self,
        rejoin: &Rejoin<'_>,
        series: &RejoinSeries,
        so_far: &mut RejoinProgress,
        sides: &mut RejoinSides,
        first: bool,
    ) -> Result<RejoinStep, SyncError> {
        let written = self.write_resource(
            rejoin.creds,
            &rejoin.url,
            &series.head.to_bytes(),
            series.head_etag.as_deref(),
        );
        let stored = match written {
            Ok(stored) => stored,
            Err(SyncError::PreconditionFailed | SyncError::NotFound) => {
                return Ok(RejoinStep::ReadAgain);
            }
            // A Split's first write was the new Series.
            Err(err) => return rejoin.write_failed(err, first && !rejoin.split),
        };
        lock(rejoin.store).record_server_copy_keeping_delete(
            rejoin.calendar.id,
            &rejoin.change.target.href,
            stored.etag.as_deref(),
            &stored.raw,
            None,
        )?;
        let confirmed = stored.confirmed;
        if stored.is_what_the_put_wrote() {
            sides.old = stored.raw;
            if let Ok(made) = parse_fresh(&sides.old) {
                sides.taken = sides.taken.landed_as(&made);
            }
            rejoin.note(so_far, sides)?;
            so_far.landed = Some(String::from_utf8_lossy(&sides.old).into_owned());
        }
        // The new Series goes only after a look that shows its Occurrences
        // back in the old one, and nothing new in it: a server may ignore the
        // DELETE's If-Match.
        Ok(if rejoin.split && confirmed {
            RejoinStep::Done
        } else {
            RejoinStep::ReadAgain
        })
    }

    /// A Split, in ADR 0005's order: truncate the old Series first
    /// (`If-Match`), then create the new one — that order never duplicates
    /// an Occurrence. A 412 on the truncate sends neither; the create is
    /// retried until confirmed, and a collision there is checked for
    /// whether an earlier attempt already landed it.
    #[allow(clippy::too_many_arguments)]
    fn push_split(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intent: &Intent,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let Intent::Split {
            at,
            uid,
            href: tail_href,
            phase: start_phase,
            changes: split_changes,
        } = intent
        else {
            unreachable!("push_split is only called for a Split intent")
        };
        let mut revision = change.revision;
        let url = resource_url_for(creds, calendar, &change.target.href)?;
        let tail_url = resource_url_for(creds, calendar, tail_href)?;
        let mut tail_bytes: Option<Vec<u8>> = None;
        let mut truncate_done = false;
        let mut replaced_head = match &change.replaced {
            Some(Replaced::Split { head, old, .. }) => Some((head.clone(), old.clone())),
            _ => None,
        };
        let mut phase = *start_phase;
        // An Attempted phase carried into this push is an earlier
        // attempt whose outcome was never answered: a 412 on *this*
        // attempt definitively rejects only this attempt, and must not
        // clear the earlier uncertainty along with it.
        let uncertain_outstanding = phase == SplitPhase::Attempted;
        // Persists this Split's phase evidence, reporting whether the
        // row was there to mark: a change discarded while its fetch was
        // in flight has no row left, and the push must stop before any
        // PUT goes out for it. Attempted is written before the PUT, so
        // an uncertain outcome (PUT landed, answer lost) still protects
        // the tail; Confirmed only ever follows a direct 2xx; a
        // definitively rejected attempt clears back to None at once, so
        // neither a later fetch nor the user can mistake it for landed.
        // Compare-and-swap on (phase, revision): transitions only
        // apply from the exact state this push believes current, so a
        // concurrent push's Confirmed can never be cleared by this
        // push's stale snapshot, nor a discarding user's removal
        // mistaken for one. `attempt_rev` is the revision token of
        // this push's own Attempted mark.
        let mut attempt_rev: Option<u32> = None;
        let phase_text = |phase: SplitPhase| -> &'static str {
            match phase {
                SplitPhase::None => "none",
                SplitPhase::Attempted => "attempted",
                SplitPhase::Confirmed => "confirmed",
            }
        };
        let persist_phase = |store: &Mutex<Store>,
                             expect_rev: u32,
                             phase: SplitPhase|
         -> Result<Option<u32>, SyncError> {
            let split = Intent::Split {
                at: (*at).clone(),
                uid: (*uid).clone(),
                href: (*tail_href).clone(),
                phase,
                changes: split_changes.clone(),
            };
            Ok(lock(store).set_intent_at_revision(change.id, expect_rev, &split.to_stored().1)?)
        };
        for _ in 0..REPLAYS {
            let before = lock(store).server_copy(calendar.id, &change.target.href)?;
            let before_etag = before.as_ref().and_then(|row| row.etag.clone());
            let before_version = before.as_ref().map(|row| row.version);
            let before_raw = before.map(|row| row.raw);
            let (fresh, mut event) = match self.fetch_fresh(creds, &url)? {
                Fresh::Present(fetched) => {
                    let FetchedEvent { fresh, event } = *fetched;
                    (fresh, event)
                }
                Fresh::Gone => {
                    // An Attempted phase standing at exactly this push's
                    // snapshot revision with no recorded attempt outcome
                    // may still be in flight in a concurrent push (its
                    // PUT has not answered): a 404 read meanwhile proves
                    // nothing about that PUT, so the phase and the saved
                    // tail stay protected and this push simply defers.
                    // Once a deferral is recorded (attempts > 0) no PUT
                    // is still outstanding for this revision and the
                    // settlement below may proceed.
                    if phase == SplitPhase::Attempted
                        && attempt_rev.is_none()
                        && change.attempts == 0
                    {
                        return Ok(Outcome::at(OutcomeKind::RetryLater, revision));
                    }
                    // A Confirmed truncate whose head was deleted since:
                    // the confirmation itself is proof, so finish the
                    // Split from the saved tail instead of clearing the
                    // phase and stranding its Occurrences. The head's
                    // deletion is recorded first, under the same ETag,
                    // bytes, and revision checks as an ordinary 404
                    // settlement (the intent itself stands: Confirmed
                    // is not cleared, and its revision does not move) —
                    // otherwise the cached untruncated head would
                    // outlive the Split intent and resurrect beside
                    // the tail in the view.
                    if phase == SplitPhase::Confirmed && attempt_rev.is_none() {
                        let recorded = lock(store).settle_gone(
                            change.id,
                            change.revision,
                            calendar.id,
                            &change.target.href,
                            before_etag.as_deref(),
                            before_raw.as_deref(),
                            before_version,
                            None,
                            false,
                        )?;
                        if !recorded {
                            return Ok(Outcome::at(OutcomeKind::Discarded, revision));
                        }
                        truncate_done = true;
                        break;
                    }
                    // Settled atomically: ETag comparison, the
                    // revision-checked phase clear, and the tombstone
                    // commit in one transaction. A delayed 404 landing
                    // after a concurrent push confirmed the truncate
                    // (whose revision moved even when its read-back
                    // failed and the ETag stayed put) stands down here
                    // instead of clearing that phase or tombstoning the
                    // fresh head.
                    let clear_rev = attempt_rev.unwrap_or(change.revision);
                    let cleared = Intent::Split {
                        at: (*at).clone(),
                        uid: (*uid).clone(),
                        href: (*tail_href).clone(),
                        phase: SplitPhase::None,
                        changes: split_changes.clone(),
                    };
                    let settled = lock(store).settle_gone(
                        change.id,
                        clear_rev,
                        calendar.id,
                        &change.target.href,
                        before_etag.as_deref(),
                        before_raw.as_deref(),
                        before_version,
                        Some(&cleared.to_stored().1),
                        false,
                    )?;
                    if !settled {
                        return Ok(Outcome::at(OutcomeKind::Discarded, revision));
                    }
                    revision = clear_rev + 1;
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::EVENT_GONE.into()),
                        revision,
                    ));
                }
                Fresh::Unreadable => {
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::UNREADABLE_COPY.into()),
                        revision,
                    ));
                }
                Fresh::Unavailable => return Ok(Outcome::at(OutcomeKind::RetryLater, revision)),
            };
            // A head that became another organizer's is not the user's to
            // truncate. One already truncated and confirmed is left alone:
            // only the saved tail, the user's own Series, is still to land.
            let me = lock(store).user_addresses(calendar.id)?;
            let refusal = if event.replaced_for(split_changes.as_ref()) {
                Some(pending::EVENT_GONE)
            } else if event.organized_by_another(&me)
                || event.invites_for_another(split_changes.as_ref(), &me)
            {
                Some(pending::READ_ONLY)
            } else {
                None
            };
            let tail = event.split_tail(at, uid);
            if let Some(reason) = refusal
                && (phase != SplitPhase::Confirmed || tail.is_ok())
            {
                return Ok(Outcome::at(OutcomeKind::Conflict(reason.into()), revision));
            }
            // Compose the tail from this fresh copy before truncating: once
            // the truncate lands, the cut Occurrence is gone to compose from.
            match tail {
                Ok(tail) => {
                    let mut tail = tail;
                    if let Some(changes) = split_changes {
                        let mut parsed = match EventResource::parse(&tail) {
                            Ok(parsed) => parsed,
                            Err(_) => {
                                return Ok(Outcome::at(
                                    OutcomeKind::Conflict(pending::UNREADABLE_COPY.into()),
                                    revision,
                                ));
                            }
                        };
                        if event.retime_tail(&mut parsed, at, changes).is_err() {
                            return Ok(Outcome::at(
                                OutcomeKind::Conflict(pending::EDIT_NO_LONGER_APPLIES.into()),
                                revision,
                            ));
                        }
                        tail = parsed.to_bytes();
                    }
                    tail_bytes = Some(tail);
                }
                Err(SplitError::CutGone) => {
                    // The cut is gone from this copy. Only a confirmed
                    // truncate of *this* Split proves we removed it: an
                    // attempt — even one whose bound the standing copy
                    // happens to match — is not proof, because another
                    // client truncating to the same bound looks exactly
                    // the same, RDATEs and all. Unconfirmed stays a
                    // Conflict with the tail preserved locally.
                    if phase != SplitPhase::Confirmed || !event.ends_before(at).unwrap_or(false) {
                        return Ok(Outcome::at(
                            OutcomeKind::Conflict(pending::OCCURRENCE_GONE.into()),
                            revision,
                        ));
                    }
                    truncate_done = true;
                }
                Err(SplitError::NotSeries) => {
                    // A confirmed truncate can leave a one-off head
                    // (DTSTART plus partitioned RDATEs, no rule left):
                    // recognized by the persisted confirmation agreeing
                    // with a head that ends before the cut — unconfirmed
                    // one-off heads stay on the conflict path.
                    if phase == SplitPhase::Confirmed && event.ends_before(at).unwrap_or(false) {
                        truncate_done = true;
                    } else {
                        return Ok(Outcome::at(
                            OutcomeKind::Conflict(pending::EVENT_GONE.into()),
                            revision,
                        ));
                    }
                }
                Err(SplitError::BadCut) => {
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::UNREADABLE_INTENT.into()),
                        revision,
                    ));
                }
                Err(SplitError::UnresolvedZone) => {
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::UNREADABLE_COPY.into()),
                        revision,
                    ));
                }
            }
            if truncate_done {
                if let Some(tail) = &tail_bytes {
                    lock(store).record_local_copy(calendar.id, tail_href, tail)?;
                }
                lock(store).record_server_copy_keeping_delete(
                    calendar.id,
                    &change.target.href,
                    fresh.etag.as_deref(),
                    &fresh.raw,
                    None,
                )?;
                break;
            }
            let was = event.clone();
            if let Err(err) = event.truncate_at(at) {
                return Ok(Outcome::at(
                    OutcomeKind::Conflict(match err {
                        SplitError::CutGone | SplitError::NotSeries => {
                            pending::OCCURRENCE_GONE.into()
                        }
                        SplitError::BadCut => pending::UNREADABLE_INTENT.into(),
                        SplitError::UnresolvedZone => pending::UNREADABLE_COPY.into(),
                    }),
                    revision,
                ));
            }
            if fresh.etag.is_none() {
                // No validator, no safe truncate (same rule as edits):
                // keep the intent for a sync that can prove its write.
                return Ok(Outcome::at(OutcomeKind::NoValidator, revision));
            }
            // Attempted and the recomposed tail are persisted in ONE
            // store transaction, checked against this push's expected
            // phase+revision, BEFORE the PUT goes out: if the user
            // discarded this Split while the fetch was in flight, no
            // row remains to mark and neither tail nor PUT may follow;
            // a concurrent push's transition likewise aborts this one.
            let Some(tail) = &tail_bytes else {
                return Ok(Outcome::at(OutcomeKind::RetryLater, revision));
            };
            let attempted = Intent::Split {
                at: (*at).clone(),
                uid: (*uid).clone(),
                href: (*tail_href).clone(),
                phase: SplitPhase::Attempted,
                changes: split_changes.clone(),
            };
            let head = Patch::between(&was, &event);
            let old = String::from_utf8_lossy(&event.to_bytes()).into_owned();
            let saved = lock(store).save_split_tail_attempt(
                change.id,
                phase_text(phase),
                attempt_rev.unwrap_or(change.revision),
                &attempted.to_stored().1,
                calendar.id,
                tail_href,
                tail,
            )?;
            let Some(rev) = saved else {
                return Ok(Outcome::at(OutcomeKind::Discarded, revision));
            };
            attempt_rev = Some(rev);
            revision = rev;
            phase = SplitPhase::Attempted;
            // What the truncate takes away, for an Undo to give back.
            lock(store).note_replaced(
                change.id,
                rev,
                &Replaced::Split {
                    head: head.clone(),
                    old: old.clone(),
                    tail: String::from_utf8_lossy(tail).into_owned(),
                },
            )?;
            replaced_head = Some((head, old));
            lock(store).record_server_copy_keeping_delete(
                calendar.id,
                &change.target.href,
                fresh.etag.as_deref(),
                &fresh.raw,
                None,
            )?;
            wrote.set(true);
            match self.put_resource(creds, &url, &event.to_bytes(), fresh.etag.as_deref()) {
                Ok((effective, PutConfirmation::Confirmed(put_etag))) => {
                    // The PUT answered 2xx directly: confirmed, whatever
                    // the read-back says. Only now does a missing cut
                    // prove this Split truncated the head. Read back
                    // from the URL that accepted the write.
                    let confirmed = match attempt_rev {
                        Some(rev) => persist_phase(store, rev, SplitPhase::Confirmed)?,
                        None => None,
                    };
                    if let Some(new_rev) = confirmed {
                        attempt_rev = Some(new_rev);
                        revision = new_rev;
                    } else {
                        // A concurrent push transitioned first (cleared
                        // or confirmed): our own PUT just answered 2xx
                        // directly, which is proof regardless — record
                        // Confirmed unconditionally while the row
                        // lives, advancing the revision in the same
                        // operation so the returned token invalidates
                        // the concurrent attempt's outcome (adopting
                        // its standing revision would share a token
                        // with its Attempted outcome instead).
                        let forced = Intent::Split {
                            at: (*at).clone(),
                            uid: (*uid).clone(),
                            href: (*tail_href).clone(),
                            phase: SplitPhase::Confirmed,
                            changes: split_changes.clone(),
                        };
                        let Some(forced_rev) = lock(store)
                            .set_intent_bumping_revision(change.id, &forced.to_stored().1)?
                        else {
                            return Ok(Outcome::at(OutcomeKind::Discarded, revision));
                        };
                        attempt_rev = Some(forced_rev);
                        revision = forced_rev;
                    }
                    match self.read_resource(creds, &effective) {
                        Ok(Some(mut stored)) => {
                            lock(store).record_server_copy_keeping_delete(
                                calendar.id,
                                &change.target.href,
                                stored.etag.as_deref(),
                                &stored.raw,
                                None,
                            )?;
                            stored.put_etag = put_etag;
                            if stored.is_what_the_put_wrote()
                                && let Some((head, old)) = &mut replaced_head
                            {
                                *old = String::from_utf8_lossy(&stored.raw).into_owned();
                                // Kept if the create has to wait.
                                lock(store).note_replaced(
                                    change.id,
                                    revision,
                                    &Replaced::Split {
                                        head: head.clone(),
                                        old: old.clone(),
                                        tail: String::from_utf8_lossy(tail).into_owned(),
                                    },
                                )?;
                            }
                        }
                        Ok(None) => return Ok(Outcome::at(OutcomeKind::RetryLater, revision)),
                        Err(err) => return settle_failure(err, revision),
                    }
                    truncate_done = true;
                    break;
                }
                // A receipt-chain answer does not establish the
                // mutation: stay Attempted (tail protected) and let a
                // later sync verify the head before creating anything.
                Ok((_, PutConfirmation::Uncertain)) => {
                    return Ok(Outcome::at(OutcomeKind::RetryLater, revision));
                }
                Err(SyncError::PreconditionFailed) | Err(SyncError::NotFound) => {
                    // Definitively rejected: this attempt landed nothing.
                    // Clear it at once — before the retry's fetch — so a
                    // later missing cut can never be attributed to it.
                    // Unless an earlier attempt is still uncertain: its
                    // PUT may yet land, and clearing would let a later
                    // discard strand the tail it truncated.
                    if !uncertain_outstanding
                        && let Some(rev) = attempt_rev
                        && let Some(new_rev) = persist_phase(store, rev, SplitPhase::None)?
                    {
                        attempt_rev = Some(new_rev);
                        revision = new_rev;
                        phase = SplitPhase::None;
                    }
                    continue;
                }
                Err(err) => {
                    // A definitive rejection (4xx/403) proves nothing
                    // landed: clear the attempt so discard works again.
                    // Anything else (network, 5xx) stays uncertain and
                    // keeps the Attempted protection.
                    if !uncertain_outstanding
                        && matches!(err, SyncError::Rejected(_) | SyncError::Forbidden)
                        && let Some(rev) = attempt_rev
                        && let Some(new_rev) = persist_phase(store, rev, SplitPhase::None)?
                    {
                        revision = new_rev;
                    }
                    return settle_failure(err, revision);
                }
            }
        }
        if !truncate_done {
            // Every replay lost its race on the truncate: each PUT was
            // definitively rejected, so nothing landed and the phase
            // clears — discard is available again. A 412 here goes
            // through the Conflict path (issue #7): the Series moved
            // under the cut three times, and the user decides whether
            // the Split still applies.
            if !uncertain_outstanding
                && let Some(rev) = attempt_rev
                && let Some(new_rev) = persist_phase(store, rev, SplitPhase::None)?
            {
                revision = new_rev;
            }
            return Ok(Outcome::at(
                OutcomeKind::Conflict(pending::SPLIT_RACED.into()),
                revision,
            ));
        }
        // The truncate stands (or stood already); the create is what may
        // still owe. Without composed tail bytes there is nothing to land.
        let Some(tail) = tail_bytes.or_else(|| {
            lock(store)
                .server_copy(calendar.id, tail_href)
                .ok()
                .flatten()
                .map(|row| row.raw)
        }) else {
            return Ok(Outcome::at(OutcomeKind::RetryLater, revision));
        };
        wrote.set(true);
        match self.create_resource(creds, &tail_url, &tail) {
            Ok(stored) => {
                let landed_uid = EventResource::parse(&stored.raw)
                    .map(|event| event.uid().to_owned())
                    .unwrap_or_default();
                if landed_uid != *uid {
                    return Ok(Outcome::at(
                        OutcomeKind::Conflict(pending::rejected(412)),
                        revision,
                    ));
                }
                let verified = match (&stored.put_etag, &stored.etag) {
                    (Some(put), Some(get)) if put == get => Some(put.as_str()),
                    _ => None,
                };
                lock(store).record_server_copy_keeping_delete(
                    calendar.id,
                    tail_href,
                    stored.etag.as_deref(),
                    &stored.raw,
                    verified,
                )?;
                let sent = attempt_rev.unwrap_or(change.revision);
                if let Some((head, old)) = replaced_head {
                    lock(store).note_replaced(
                        change.id,
                        sent,
                        &Replaced::Split {
                            head,
                            old,
                            tail: if verified.is_some() {
                                String::from_utf8_lossy(&stored.raw).into_owned()
                            } else {
                                String::from_utf8_lossy(&tail).into_owned()
                            },
                        },
                    )?;
                }
                lock(store).remove_change_at_revision(change.id, sent)?;
                Ok(Outcome::at(
                    OutcomeKind::Pushed,
                    attempt_rev.unwrap_or(change.revision),
                ))
            }
            Err(SyncError::AlreadyExists) => self.adopt_if_landed(
                store,
                creds,
                &tail_url,
                tail_href,
                uid,
                change,
                attempt_rev.unwrap_or(change.revision),
            ),
            Err(err) => settle_failure(err, revision),
        }
    }
}

/// How many times one push re-fetches and replays after a 412 before it
/// backs off and tries again on a later sync.
const REPLAYS: usize = 3;

/// One resource fetched for replay. A task that took the href counts as
/// gone: the Event the intent aimed at is no longer there.
enum Fresh {
    Present(Box<FetchedEvent>),
    Gone,
    Unreadable,
    Unavailable,
}

/// A fetched resource and its parsed Event, boxed inside [`Fresh`] so the
/// enum stays small next to its unit variants.
struct FetchedEvent {
    fresh: Resource,
    event: EventResource,
}

/// What one push settled at: the kind of answer and the revision it
/// applies at. The revision is the snapshot's, unless this push's own
/// phase transitions bumped it; settling anywhere else would let an
/// earlier push's outcome land on a newer revision another push owns.
pub(super) struct Outcome {
    pub(super) kind: OutcomeKind,
    pub(super) revision: u32,
}

impl Outcome {
    fn at(kind: OutcomeKind, revision: u32) -> Self {
        Self { kind, revision }
    }
}

/// What replaying one intent came to.
pub(super) enum OutcomeKind {
    /// Landed on the server (or, for a Reply to a gone Invitation,
    /// silently done).
    Pushed,
    /// Cannot apply; the string is the Conflict's reason code.
    Conflict(String),
    /// No verdict: back off and try on a later sync. Intents never expire.
    RetryLater,
    /// No verdict either, but the reason is known: the fetched copy
    /// carried no ETag, so no safe `If-Match` write exists. Counted
    /// apart in [`super::PushReport::no_validator`] so callers can say why.
    NoValidator,
    /// The user discarded this change while its push was in flight:
    /// nothing more is sent for it, this round or any other.
    Discarded,
    /// The server forbade the write: the Calendar is read-only, so every
    /// Pending change of it reverts to the server copy.
    ReadOnlyCalendar,
    /// The read-only Calendar was reverted to the server copy: `reverted`
    /// Pending changes in all, kept as the dismissible notice.
    Reverted(u32),
    /// The claim found nothing to send: the change was removed or settled
    /// since the run read it. Nothing later on its resource may pass it.
    Gone,
    /// The change's Calendar was removed mid-run: the claim was released
    /// and nothing was sent. Its Pending changes went with it, so nothing
    /// is blocked either.
    Abandoned,
    /// Another push holds the change: wait behind it, like a backoff.
    Busy,
    /// Not tried yet: still backing off from an earlier failure. Nothing
    /// later on its resource may pass it.
    BackingOff,
    /// The Calendar was disabled mid-run: this change and the rest are
    /// held until it is re-enabled (ADR 0010).
    Held,
    /// The Conflict could not be marked at the revision the push produced
    /// (the change moved on since): it settles nothing, but later intents
    /// on its resource still wait behind it.
    Superseded,
}

/// Maps a write's failure to what the push does with it. Fatal kinds
/// (login refused, unusable setup, a broken store) propagate; a forbidden
/// write reverts the Calendar; another client error is the user's
/// `Rejected by server` Conflict to decide.
fn classify(err: SyncError) -> Result<OutcomeKind, SyncError> {
    Ok(match err {
        SyncError::Unauthorized
        | SyncError::Setup(_)
        | SyncError::Store(_)
        | SyncError::Dormant => {
            return Err(err);
        }
        SyncError::Forbidden => OutcomeKind::ReadOnlyCalendar,
        // A timeout or throttling answer is no verdict on the intent:
        // back off and try again, never a permanent Conflict.
        SyncError::Rejected(408 | 429) => OutcomeKind::RetryLater,
        SyncError::Rejected(status) => OutcomeKind::Conflict(pending::rejected(status)),
        SyncError::AlreadyExists => OutcomeKind::Conflict(pending::rejected(412)),
        SyncError::PreconditionFailed | SyncError::NotFound => OutcomeKind::RetryLater,
        SyncError::Server(_) => OutcomeKind::RetryLater,
    })
}

/// Releases a Create's claim once nothing of it can be on the server, so
/// that the user can discard it again.
fn release_create(
    store: &Mutex<Store>,
    change: &PendingChange,
    uid: &str,
) -> Result<(), SyncError> {
    let unclaimed = Intent::Create {
        uid: uid.to_owned(),
        claimed: false,
    };
    lock(store).set_intent_checked(change.id, &unclaimed.to_stored().1)?;
    Ok(())
}

/// Whether an answer proves that the write it is for did not happen.
fn refuses(err: &SyncError) -> bool {
    matches!(
        err,
        SyncError::PreconditionFailed | SyncError::AlreadyExists | SyncError::Forbidden
    ) || matches!(err, SyncError::Rejected(status) if *status != 408)
}

/// The revision and base ETag of a queued delete as they stand now, `None`
/// once it is gone: a Create that landed earlier in this same push persisted
/// its verified ETag into this Delete (await_create resolved), which the
/// snapshot taken at push start cannot see yet.
///
/// The ETag is whatever the intent carries and nothing else: for an awaited
/// Create it was persisted at landing time from the Create's own verified
/// validator. Without one (collision adoption, lost response) the delete
/// simply cannot verify — it conflicts for the user to force, never
/// borrowing an ETag the mutable row happens to hold now.
fn delete_as_queued(
    store: &Mutex<Store>,
    change: &PendingChange,
    base_etag: &Option<String>,
) -> Result<Option<(u32, Option<String>)>, SyncError> {
    let found = lock(store)
        .pending_changes()?
        .into_iter()
        .find(|pending| pending.id == change.id);
    Ok(found.map(|found| {
        let base = match Intent::from_stored(&found.kind, &found.intent) {
            Some(Intent::Delete { base_etag, .. }) => base_etag,
            _ => base_etag.clone(),
        };
        (found.revision, base)
    }))
}

/// Settles a delete whose Event the server no longer has. Records the
/// deletion first, so a row an earlier replay made live does not linger.
fn delete_found_gone(
    store: &Mutex<Store>,
    calendar: &StoredCalendar,
    change: &PendingChange,
    revision: u32,
) -> Result<Outcome, SyncError> {
    lock(store).record_server_deletion_if_server(calendar.id, &change.target.href)?;
    lock(store).remove_change_at_revision(change.id, revision)?;
    Ok(Outcome::at(OutcomeKind::Pushed, revision))
}

/// Why a delete must not reach `raw` for whose meeting it is by now.
fn wrong_organizer(
    store: &Mutex<Store>,
    calendar: &StoredCalendar,
    theirs: bool,
    raw: &[u8],
) -> Result<Option<OutcomeKind>, SyncError> {
    let read_only = || OutcomeKind::Conflict(pending::READ_ONLY.into());
    let event = EventResource::parse(raw);
    if !theirs {
        // A delete of the user's own Event must not reach a meeting that is
        // by now another organizer's: that is not what the user deleted.
        let Ok(event) = event else { return Ok(None) };
        let me = lock(store).user_addresses(calendar.id)?;
        return Ok(event.organized_by_another(&me).then(read_only));
    }
    // A delete queued on another organizer's meeting replays only onto one:
    // a copy the user organizes by now, or that is no meeting any more, must
    // not be deleted by the stale action. An unreadable copy can't be told,
    // so it is not deleted either.
    let me = lock(store).user_addresses(calendar.id)?;
    // No address to tell the user by: never guess the Event is theirs to
    // delete.
    if me.is_empty() {
        return Ok(Some(read_only()));
    }
    Ok(match event {
        Ok(event) if event.organized_by_another(&me) => None,
        Ok(_) => Some(read_only()),
        Err(_) => Some(OutcomeKind::Conflict(pending::UNREADABLE_COPY.into())),
    })
}

/// Why a delete must not remove `fresh`: it may hold an edit the user never
/// saw. Deletes never win silently: the ETag is re-checked here because SOGo
/// ignores If-Match on DELETE.
fn unverified_copy(
    fresh: &Resource,
    known_etag: Option<&str>,
    expected: Option<&str>,
    force: bool,
) -> Option<OutcomeKind> {
    // An Undo of a create asks whether the Event still reads as it
    // was written, and nothing overrides that.
    if let Some(expected) = expected {
        let unchanged = parse_fresh(&fresh.raw).is_ok_and(|event| reads_as(expected, &event));
        if !unchanged {
            return Some(OutcomeKind::Conflict(pending::UNDO_CLASH.into()));
        }
        // An edit after that read would go unseen: only If-Match makes the
        // server check it. As for an edit, a later sync tries again.
        return fresh.etag.is_none().then_some(OutcomeKind::NoValidator);
    }
    // An unchanged delete is verified only when both validators are present
    // and equal — a missing ETag on either side proves nothing (Nextcloud
    // drops it whenever it rewrites a body), so the user decides instead of
    // the delete winning by default.
    let verified = matches!((known_etag, fresh.etag.as_deref()), (Some(a), Some(b)) if a == b);
    (!verified && !force).then(|| OutcomeKind::Conflict(pending::DELETE_RACES_EDIT.into()))
}

/// What a push can replay onto: the server's copy, `None` when it is gone,
/// or why this attempt ends without one.
fn readable(fresh: Fresh) -> Result<Option<FetchedEvent>, OutcomeKind> {
    match fresh {
        Fresh::Present(found) => Ok(Some(*found)),
        Fresh::Gone => Ok(None),
        Fresh::Unreadable => Err(OutcomeKind::Conflict(pending::UNREADABLE_COPY.into())),
        Fresh::Unavailable => Err(OutcomeKind::RetryLater),
    }
}

/// The Undo of a Split, or its Redo when `split`, while it is pushed.
struct Rejoin<'a> {
    store: &'a Mutex<Store>,
    creds: &'a Credentials,
    calendar: &'a StoredCalendar,
    change: &'a PendingChange,
    intent: &'a Intent,
    uid: &'a str,
    expected: &'a str,
    patch: &'a Patch,
    tail_href: &'a str,
    tail: &'a str,
    split: bool,
    /// `tail`, parsed.
    wanted: EventResource,
    url: Url,
    tail_url: Url,
    me: Vec<String>,
}

/// Both Series as the server has them, fit to be written.
struct RejoinSeries {
    /// The old Series as it was read, and as this push wants it.
    was: EventResource,
    head: EventResource,
    head_etag: Option<String>,
    /// Whether an earlier attempt already wrote the old Series.
    head_stands: bool,
    new: Option<FetchedEvent>,
}

/// Both Series as the server keeps them: it may rewrite what it is sent,
/// which is no change to refuse a Redo for.
struct RejoinSides {
    taken: Patch,
    old: Vec<u8>,
    new: Vec<u8>,
}

/// What a push of a [`Rejoin`] carries from one attempt to the next.
struct RejoinProgress {
    /// What was last noted to be replaced, `None` before any write.
    noted: Option<Replaced>,
    /// The old Series as the server keeps what this push wrote.
    landed: Option<String>,
}

/// How a write of a [`Rejoin`] leaves it.
enum RejoinStep {
    Done,
    ReadAgain,
    Stop(Outcome),
}

impl Rejoin<'_> {
    /// Records the old Series as it was read, then checks both before either
    /// is written.
    fn judge(
        &self,
        head: FetchedEvent,
        new: Option<FetchedEvent>,
        so_far: &RejoinProgress,
    ) -> Result<Result<RejoinSeries, OutcomeKind>, SyncError> {
        lock(self.store).record_server_copy_keeping_delete(
            self.calendar.id,
            &self.change.target.href,
            head.fresh.etag.as_deref(),
            &head.fresh.raw,
            None,
        )?;
        // By now another organizer's: not what the user undoes.
        let theirs = |found: &FetchedEvent| found.event.organized_by_another(&self.me);
        if theirs(&head) || new.as_ref().is_some_and(theirs) {
            return Ok(Err(OutcomeKind::Conflict(pending::READ_ONLY.into())));
        }
        let clash = || Ok(Err(OutcomeKind::Conflict(pending::UNDO_CLASH.into())));
        let was = head.event;
        let head_stands = self.head_stands(&was, so_far);
        let Some(wanted_head) = self.wanted_head(&was, head_stands) else {
            return clash();
        };
        let fits = match &new {
            Some(found) => self.take_new_series(found, so_far)?,
            None => self.split || head_stands,
        };
        if !fits {
            return clash();
        }
        // Without an ETag nothing would guard either write.
        let unguarded = |fresh: &Resource| fresh.etag.is_none();
        if !head_stands && unguarded(&head.fresh)
            || !self.split && new.as_ref().is_some_and(|found| unguarded(&found.fresh))
        {
            return Ok(Err(OutcomeKind::NoValidator));
        }
        Ok(Ok(RejoinSeries {
            was,
            head: wanted_head,
            head_etag: head.fresh.etag,
            head_stands,
            new,
        }))
    }

    /// Whether the old Series was written by an earlier attempt, as the patch
    /// says or as the server made of it.
    fn head_stands(&self, was: &EventResource, so_far: &RejoinProgress) -> bool {
        self.patch.stands_in(was)
            || so_far.landed.as_ref().is_some_and(|raw| reads_as(raw, was))
            // Once a write was tried, all of its Occurrences will do: without
            // the ETag of that write nothing tells what the server made of it.
            || so_far.noted.is_some() && self.patch.is_back_in(was)
    }

    /// The old Series as this push wants it, `None` where it no longer is
    /// what the user undoes.
    fn wanted_head(&self, was: &EventResource, head_stands: bool) -> Option<EventResource> {
        if was.uid() != self.uid {
            return None;
        }
        let mut head = was.clone();
        let fits = head_stands
            || reads_as(self.expected, was) && self.intent.replay_over(&mut head).is_ok();
        fits.then_some(head)
    }

    /// Records the new Series found on the server. Whether it is the one this
    /// push is about: not changed since, and nothing else in its place.
    fn take_new_series(
        &self,
        found: &FetchedEvent,
        so_far: &RejoinProgress,
    ) -> Result<bool, SyncError> {
        let (etag, raw) = (found.fresh.etag.as_deref(), &found.fresh.raw);
        let ours = found.event.same_content(&self.wanted)
            || matches!(&so_far.noted, Some(Replaced::Split { tail, .. }) if reads_as(tail, &found.event));
        if !ours {
            lock(self.store).record_server_copy(self.calendar.id, self.tail_href, etag, raw)?;
        } else if self.split {
            // Sent by an attempt whose answer was lost: from now on it is the
            // server's.
            lock(self.store).record_server_copy_keeping_delete(
                self.calendar.id,
                self.tail_href,
                etag,
                raw,
                None,
            )?;
        }
        Ok(ours)
    }

    fn sides(&self, series: &RejoinSeries, so_far: &RejoinProgress) -> RejoinSides {
        RejoinSides {
            taken: match &so_far.noted {
                Some(Replaced::Split { head, .. }) if series.head_stands => head.clone(),
                _ => Patch::between(&series.was, &series.head),
            },
            old: match &so_far.landed {
                Some(raw) if series.head_stands => raw.as_bytes().to_vec(),
                _ => series.head.to_bytes(),
            },
            new: match &series.new {
                Some(found) if self.split => found.fresh.raw.clone(),
                _ => self.tail.as_bytes().to_vec(),
            },
        }
    }

    /// Notes what this push replaces, `false` once the change is gone.
    fn note(&self, so_far: &mut RejoinProgress, sides: &RejoinSides) -> Result<bool, SyncError> {
        let replaced = so_far.noted.insert(Replaced::Split {
            head: sides.taken.clone(),
            old: String::from_utf8_lossy(&sides.old).into_owned(),
            tail: String::from_utf8_lossy(&sides.new).into_owned(),
        });
        Ok(lock(self.store).note_replaced(self.change.id, self.change.revision, replaced)?)
    }

    /// Settles a write that failed. Nothing of the change stands when its
    /// very `first` write is not allowed, so a Calendar turned read-only can
    /// revert it.
    fn write_failed(&self, err: SyncError, first: bool) -> Result<RejoinStep, SyncError> {
        if first && matches!(err, SyncError::Forbidden) {
            lock(self.store).forget_replaced(self.change.id, self.change.revision)?;
        }
        settle_failure(err, self.change.revision).map(RejoinStep::Stop)
    }
}

/// Whether `raw` reads as `event`.
fn reads_as(raw: &str, event: &EventResource) -> bool {
    parse_fresh(raw.as_bytes()).is_ok_and(|parsed| parsed.same_content(event))
}

/// [`classify`], settled at the revision the failed push was working at.
fn settle_failure(err: SyncError, revision: u32) -> Result<Outcome, SyncError> {
    Ok(Outcome::at(classify(err)?, revision))
}

/// A 403 on a write of a meeting the user organizes is the server's
/// scheduling saying no (RFC 6638 §3.2.4), not the Calendar losing write
/// access: the change stays as the user's Conflict instead of reverting
/// everything queued there. So does a refused delete of another organizer's
/// meeting: that is about the meeting too.
fn keep_refused_meeting(
    store: &Mutex<Store>,
    calendar: &StoredCalendar,
    change: &PendingChange,
    outcome: Outcome,
) -> Result<Outcome, SyncError> {
    if !matches!(outcome.kind, OutcomeKind::ReadOnlyCalendar) {
        return Ok(outcome);
    }
    let intent = Intent::from_stored(&change.kind, &change.intent);
    if matches!(intent, Some(Intent::Delete { theirs: true, .. })) {
        return Ok(Outcome::at(
            OutcomeKind::Conflict(pending::rejected(403)),
            outcome.revision,
        ));
    }
    let me = lock(store).user_addresses(calendar.id)?;
    // The server's copies as well as the local view: a delete hides the
    // Event there, and an edit may have taken its last attendee away.
    let hosted = {
        let store = lock(store);
        let mut copies = vec![store.server_copy(calendar.id, &change.target.href)?];
        if let Some(Intent::Split { href, .. } | Intent::Rejoin { href, .. }) = &intent {
            copies.push(store.server_copy(calendar.id, href)?);
        }
        store
            .local_event_at(calendar.id, &change.target.href)?
            .is_some_and(|local| local.event.organized_by_me(&me))
            || copies.into_iter().flatten().any(|copy| {
                EventResource::parse(&copy.raw).is_ok_and(|event| event.organized_by_me(&me))
            })
    };
    if !hosted {
        return Ok(outcome);
    }
    // The refusal proves nothing landed, so a Create can be discarded again.
    if let Some(Intent::Create { uid, .. }) = intent {
        let unclaimed = Intent::Create {
            uid,
            claimed: false,
        };
        lock(store).set_intent_checked(change.id, &unclaimed.to_stored().1)?;
    }
    Ok(Outcome::at(
        OutcomeKind::Conflict(pending::SCHEDULING_REFUSED.into()),
        outcome.revision,
    ))
}

fn parse_fresh(raw: &[u8]) -> Result<EventResource, ()> {
    EventResource::parse(raw).map_err(|_| ())
}

/// Whether a Reply's answer shows on the very attendee line the intent named
/// of the read-back: a 2xx PUT that did not store it is a failed Reply, not a
/// sent one (#22 rule 3). The returned resource may spell the Override's
/// RECURRENCE-ID differently than the copy the intent was queued against, so
/// the queued identity is resolved against it first.
fn reply_persisted(raw: &[u8], intent: &Intent, recurrence_id: &str) -> bool {
    let Intent::Edit(crate::ical::Edit::SetPartstat {
        attendee, partstat, ..
    }) = intent
    else {
        return false;
    };
    parse_fresh(raw).is_ok_and(|event| event.carries_answer(attendee, partstat, recurrence_id))
}

/// Whether a forced resend reached a delivery attempt: the ORGANIZER's
/// `SCHEDULE-STATUS` now reports one of RFC 6638 §3.2.9's delivery codes
/// (1.0 in progress, 1.1 sent, 1.2 delivered). A failure code, 2.3
/// ("invalid parameter ignored", §7.2), an unknown code or no status at
/// all proves nothing was sent. The value is a statcode or a quoted list
/// of them (§7.3): the first one speaks for this Reply.
fn resend_delivered(after: Option<&str>) -> bool {
    after.is_some_and(|after| {
        matches!(
            crate::attendees::schedule_code(after),
            "1.0" | "1.1" | "1.2"
        )
    })
}

/// The URL of one stored resource path on this Account's server.
fn resource_url_for(
    creds: &Credentials,
    calendar: &StoredCalendar,
    path: &str,
) -> Result<Url, SyncError> {
    let base = checked_url(&creds.base_url).map_err(|err| SyncError::Setup(err.to_string()))?;
    let cal_url = calendar_url(&base, &calendar.href)?;
    resource_url(&cal_url, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schedule_status_is_read_from_parameters_not_text() {
        let with = parse_fresh(
            b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
              BEGIN:VEVENT\r\nUID:x@tca\r\nDTSTAMP:20261201T000000Z\r\n\
              DTSTART:20261214T090000Z\r\n\
              ORGANIZER;SCHEDULE-STATUS=1.1:mailto:chair@example.org\r\n\
              END:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        assert!(with.has_schedule_status());
        // Text that merely says it is not the parameter.
        let text = parse_fresh(
            b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
              BEGIN:VEVENT\r\nUID:x@tca\r\nDTSTAMP:20261201T000000Z\r\n\
              DTSTART:20261214T090000Z\r\nSUMMARY:SCHEDULE-STATUS\r\n\
              END:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        assert!(!text.has_schedule_status());
    }

    #[test]
    fn a_resend_counts_only_documented_delivery_codes() {
        for delivered in ["1.0", "1.1", "1.2", "\"1.1\"", "1.1,5.1"] {
            assert!(resend_delivered(Some(delivered)), "{delivered}");
        }
        // Undefined 1.x codes, a malformed prefix match, failures: no proof.
        for not in ["1.3", "10", "1", "2.3", "5.1", ""] {
            assert!(!resend_delivered(Some(not)), "{not}");
        }
        assert!(!resend_delivered(None));
    }

    #[test]
    fn a_reply_is_persisted_only_when_the_intents_line_carries_the_answer() {
        let raw = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
            BEGIN:VEVENT\r\nUID:x@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T090000Z\r\nORGANIZER:mailto:chair@example.org\r\n\
            ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let answer = |attendee: &str, partstat: &str| {
            Intent::Edit(crate::ical::Edit::SetPartstat {
                attendee: attendee.into(),
                partstat: partstat.into(),
                recurrence_id: String::new(),
                resend: false,
                uid: "x@tca".into(),
            })
        };
        assert!(reply_persisted(
            raw,
            &answer("mailto:me@example.org", "ACCEPTED"),
            ""
        ));
        assert!(!reply_persisted(
            raw,
            &answer("mailto:me@example.org", "DECLINED"),
            ""
        ));
        // The line the intent names is the one checked, not any of the user's.
        assert!(!reply_persisted(
            raw,
            &answer("mailto:other@example.org", "ACCEPTED"),
            ""
        ));

        // A scoped answer must be on an actual Override: the Primary's own
        // matching answer is not read as the Occurrence's.
        let series = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
            BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T090000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\n\
            ORGANIZER:mailto:chair@example.org\r\n\
            ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert!(!reply_persisted(
            series,
            &answer("mailto:me@example.org", "ACCEPTED"),
            "20261215T090000Z"
        ));
        let with_override = String::from_utf8(series.to_vec()).unwrap().replace(
            "END:VCALENDAR\r\n",
            "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             RECURRENCE-ID:20261215T090000Z\r\nDTSTART:20261215T090000Z\r\n\
             ORGANIZER:mailto:chair@example.org\r\n\
             ATTENDEE;PARTSTAT=TENTATIVE:mailto:me@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        );
        assert!(reply_persisted(
            with_override.as_bytes(),
            &answer("mailto:me@example.org", "TENTATIVE"),
            "20261215T090000Z"
        ));
    }
}
