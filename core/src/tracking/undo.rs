// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! How Time tracking reverses its own actions (ADR 0026): directly in
//! Clockodo, as every Time entry write does. Each try reads the entry first,
//! so what an unanswered try did is found out before anything is sent.

use std::sync::Mutex;

use jiff::Timestamp;

use super::{
    Connection, before_lock,
    clockodo::{Created, Live, NewEntry, TimeTracker, TrackerError},
    day_in, guard_absence, require_connection, spans_days,
    store::StoredTimeEntry,
};
use crate::{
    api::{ApiError, ErrorKind},
    history::{Action, ActionKind, Direction, Domain, Obstacle, Refusal, Tally, UndoOutcome},
    logging::{self, Category, Level, Operation},
    mutex::lock,
    store::Store,
};

/// One Time entry an action changed.
#[derive(Clone, Debug)]
struct Part {
    /// The Clockodo user it belongs to.
    user: i64,
    /// The entry before the action and after it; `None` where there is none.
    before: Option<StoredTimeEntry>,
    after: Option<StoredTimeEntry>,
    /// Why the entry it deleted can't be booked again: one on a bill would be
    /// billed a second time.
    refuses: Option<Refusal>,
    /// Reversing it was tried and not answered. For an entry to book again,
    /// the ids Clockodo listed before that.
    tried: Option<Vec<i64>>,
}

/// What a write did to one Time entry, which had a side `None` where there
/// was none.
pub(super) struct Change {
    pub before: Option<StoredTimeEntry>,
    pub after: Option<StoredTimeEntry>,
    /// Why the entry it deleted can't be booked again.
    pub refuses: Option<Refusal>,
}

/// Why a part was not reversed.
enum Stop {
    Refused(Refusal),
    Failed(Obstacle),
    Error(ApiError),
}

impl From<TrackerError> for Stop {
    fn from(err: TrackerError) -> Self {
        match err {
            TrackerError::NeedsLogin | TrackerError::WrongLogin | TrackerError::NoKeyring => {
                Self::Failed(Obstacle::TrackerNeedsLogin)
            }
            TrackerError::RateLimited => Self::Failed(Obstacle::TrackerBusy),
            TrackerError::Unreachable(_) | TrackerError::Server(_) => {
                Self::Failed(Obstacle::TrackerUnreachable)
            }
            TrackerError::Uncertain(_) => Self::Failed(Obstacle::Unconfirmed),
            TrackerError::Stale(_) => Self::Refused(Refusal::Changed),
            TrackerError::NotFound(_) => Self::Refused(Refusal::Gone),
            TrackerError::Refused(_) | TrackerError::AbsenceRefused { .. } => {
                Self::Refused(Refusal::TrackerRefused)
            }
            err => Self::Error(err.into()),
        }
    }
}

impl From<ApiError> for Stop {
    fn from(err: ApiError) -> Self {
        match err.kind {
            ErrorKind::DoubleBooking => Self::Refused(Refusal::AbsenceBlocks),
            ErrorKind::Network => Self::Failed(Obstacle::TrackerUnreachable),
            ErrorKind::NeedsLogin => Self::Failed(Obstacle::TrackerNeedsLogin),
            _ => Self::Error(err),
        }
    }
}

/// What names an entry in the history.
pub(super) fn title(entry: &StoredTimeEntry) -> String {
    entry.text.clone().unwrap_or_else(|| entry.customer.clone())
}

/// Whether the user would call both the same entry. Names are Clockodo's to
/// change.
fn same(one: &StoredTimeEntry, other: &StoredTimeEntry) -> bool {
    let fields = |entry: &StoredTimeEntry| {
        (
            (entry.since, entry.until, entry.billable, entry.text.clone()),
            (
                entry.customer_id,
                entry.project_id,
                entry.subproject_id,
                entry.service_id,
            ),
        )
    };
    fields(one) == fields(other)
}

/// Records a save: the entry it wrote, then the covered ones it deleted.
pub(super) fn saved(
    store: &Mutex<Store>,
    entry: &StoredTimeEntry,
    changes: Vec<Change>,
    connection: &Connection<'_>,
) -> Result<Option<u32>, ApiError> {
    let kind = match changes.first() {
        Some(Change {
            before: Some(_), ..
        }) => ActionKind::EditEntry,
        _ => ActionKind::BookEntry,
    };
    record(store, kind, title(entry), changes, connection)
}

/// Records the deletion of `entry`.
pub(super) fn deleted(
    store: &Mutex<Store>,
    gone: Change,
    connection: &Connection<'_>,
) -> Result<Option<u32>, ApiError> {
    let title = gone.before.as_ref().map_or_else(String::new, title);
    if gone.refuses == Some(Refusal::Unsupported) {
        irreversible(store, ActionKind::DeleteEntry, title, connection);
        return Ok(None);
    }
    record(
        store,
        ActionKind::DeleteEntry,
        title,
        vec![gone],
        connection,
    )
}

fn record(
    store: &Mutex<Store>,
    kind: ActionKind,
    title: String,
    changes: Vec<Change>,
    connection: &Connection<'_>,
) -> Result<Option<u32>, ApiError> {
    let store = lock(store);
    // Another login is connected by now: its history is not this one's.
    if !connection.is_same_login(&store)? {
        return Ok(None);
    }
    let Some(user) = store.time_tracker()?.map(|tracker| tracker.user_id) else {
        return Ok(None);
    };
    let parts: Vec<Part> = changes
        .into_iter()
        // A save that changed nothing is no action.
        .filter(|change| {
            !matches!((&change.before, &change.after), (Some(before), Some(after)) if same(before, after))
        })
        .map(|change| Part {
            user,
            before: change.before,
            after: change.after,
            refuses: change.refuses,
            tried: None,
        })
        .collect();
    if parts.is_empty() {
        return Ok(None);
    }
    let mut history = store.history();
    history.record(Domain::Tracking, kind, title, Some(parts));
    Ok(Some(history.latest()))
}

/// Records an action Undo can only explain, unless another login is
/// connected by now: its history is not this one's.
pub(super) fn irreversible(
    store: &Mutex<Store>,
    kind: ActionKind,
    title: String,
    connection: &Connection<'_>,
) {
    let store = lock(store);
    if !matches!(connection.is_same_login(&store), Ok(true)) {
        return;
    }
    store
        .history()
        .record::<Part>(Domain::Tracking, kind, title, None);
}

/// For a write that failed: one whose result is unknown takes its place, so
/// that Undo explains it instead of reaching past it.
pub(super) fn unknown(
    store: &Mutex<Store>,
    kind: ActionKind,
    title: &str,
    connection: &Connection<'_>,
) -> impl FnOnce(&ApiError) {
    move |err| {
        if err.kind == ErrorKind::BookingUncertain {
            irreversible(store, kind, title.trim().to_owned(), connection);
        }
    }
}

/// Turns `action`, started with [`History::start`], and files it again.
///
/// [`History::start`]: crate::history::History::start
pub fn turn(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    direction: Direction,
    action: Action,
    zone: &str,
) -> Result<UndoOutcome, ApiError> {
    logging::outcome(
        Category::Tracking,
        Operation::new(match direction {
            Direction::Undo => "undo",
            Direction::Redo => "redo",
        }),
        Level::Info,
        || turn_parts(tracker, store, direction, action, zone),
        |_| Vec::new(),
    )
}

fn turn_parts(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    direction: Direction,
    action: Action,
    zone: &str,
) -> Result<UndoOutcome, ApiError> {
    let view = action.view();
    let Some(parts) = action.parts::<Part>().cloned() else {
        return Ok(UndoOutcome::Refused {
            action: view,
            reason: Refusal::Unsupported,
        });
    };
    let connection = match require_connection(tracker, store) {
        Ok(connection) => connection,
        Err(err) => {
            lock(store).history().keep(direction, action);
            if err.kind == ErrorKind::NeedsLogin {
                return Ok(UndoOutcome::Failed {
                    action: view,
                    obstacle: Obstacle::TrackerNeedsLogin,
                });
            }
            return Err(err);
        }
    };
    connection.exclusively(|| {
        let (mut turned, mut left) = (Vec::new(), Vec::new());
        let mut refusals = Vec::new();
        let (mut obstacle, mut error) = (None, None);
        // Why what covers the other entries is not there.
        let mut uncovered = None;
        for mut part in parts {
            // One that could not be asked, or is not known to have landed:
            // the rest waits with it.
            if obstacle.is_some() || error.is_some() {
                left.push(part);
                continue;
            }
            // Covered entries go only once what covers them is there.
            let covered = direction == Direction::Redo && part.before.is_none();
            if let (true, Some(reason)) = (covered, uncovered) {
                refusals.push(reason);
                continue;
            }
            match reverse(tracker, store, &mut part, zone, &connection) {
                Ok(back) => turned.push(back),
                Err(Stop::Refused(reason)) => {
                    if !covered {
                        uncovered = Some(reason);
                    }
                    refusals.push(reason);
                }
                Err(Stop::Failed(why)) => {
                    obstacle = Some(why);
                    left.push(part);
                }
                Err(Stop::Error(err)) => {
                    error = Some(err);
                    left.push(part);
                }
            }
        }
        // What was turned or refused is told now or never, so an error behind
        // it only leaves the rest waiting.
        let told = !turned.is_empty() || !refusals.is_empty();
        let tally = Tally {
            turned: turned.len(),
            refusals,
            waiting: left.len(),
            obstacle,
            notifies: false,
        };
        lock(store)
            .history()
            .turned(direction, &action, left, turned);
        match error {
            Some(err) if !told => Err(err),
            _ => Ok(tally.outcome(view)),
        }
    })
}

/// Takes `part` back in Clockodo. The answer is the part that takes that
/// back in turn.
fn reverse(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    part: &mut Part,
    zone: &str,
    connection: &Connection<'_>,
) -> Result<Part, Stop> {
    still_ours(store, part.user, connection)?;
    if let Some(reason) = part.refuses {
        return Err(Stop::Refused(reason));
    }
    refuse_locked(store, part, zone)?;
    let live = match find_live(tracker, store, part)? {
        Found::Standing(live) => live,
        Found::Landed(entry) => return Ok(part.turned(store, entry, connection)?),
    };
    let Some(wanted) = part.before.clone() else {
        still_ours(store, part.user, connection)?;
        let entry = live.as_ref().expect("a part has one side at least");
        let sent = tracker.delete(store, entry.id);
        if matches!(
            sent,
            Err(TrackerError::Unreachable(_) | TrackerError::Uncertain(_))
        ) {
            part.tried = Some(Vec::new());
        }
        sent?;
        return Ok(part.turned(store, None, connection)?);
    };
    let (Some(customers_id), Some(services_id)) = (wanted.customer_id, wanted.service_id) else {
        return Err(Stop::Refused(Refusal::Unsupported));
    };
    let time = |seconds: i64| {
        Timestamp::from_second(seconds).map_err(|err| ApiError::validation(err.to_string()))
    };
    let (since, until) = (time(wanted.since)?, time(wanted.until)?);
    if live
        .as_ref()
        .is_none_or(|entry| (entry.since, entry.until) != (wanted.since, wanted.until))
    {
        guard_absence(tracker, store, since, until, zone, live.as_ref())?;
    }
    still_ours(store, part.user, connection)?;
    let utc = |at: Timestamp| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let entry = NewEntry {
        customers_id,
        projects_id: wanted.project_id,
        subprojects_id: wanted.subproject_id,
        services_id,
        billable: u8::from(wanted.billable),
        time_since: &utc(since),
        time_until: &utc(until),
        text: wanted.text.as_deref(),
    };
    let made = send(tracker, store, part, &entry, live.as_ref())?;
    let restored = StoredTimeEntry {
        id: made.id,
        billable: made.billable,
        ..wanted
    };
    Ok(part.turned(store, Some(restored), connection)?)
}

/// Refuses once another login than the action's is the current one, and fails
/// when this one reconnected meanwhile.
fn still_ours(store: &Mutex<Store>, user: i64, connection: &Connection<'_>) -> Result<(), Stop> {
    let store = lock(store);
    let current = store
        .time_tracker()
        .map_err(ApiError::from)?
        .map(|tracker| tracker.user_id);
    if current != Some(user) {
        return Err(Stop::Refused(Refusal::OtherLogin));
    }
    // Reconnected meanwhile: the next try starts with that login.
    if !connection.is_current(&store)? {
        return Err(Stop::Failed(Obstacle::TrackerUnreachable));
    }
    Ok(())
}

/// Refuses a part with a side tca may not change: over several days, or
/// before the Edit lock.
fn refuse_locked(store: &Mutex<Store>, part: &Part, zone: &str) -> Result<(), Stop> {
    let edit_lock = lock(store).edit_lock().map_err(ApiError::from)?;
    for entry in [&part.before, &part.after].into_iter().flatten() {
        if spans_days(entry.since, entry.until, zone) {
            return Err(Stop::Refused(Refusal::MultiDay));
        }
        if before_lock(&day_in(entry.since, zone), edit_lock.as_deref()) {
            return Err(Stop::Refused(Refusal::EditLocked));
        }
    }
    Ok(())
}

/// What an Undo finds in Clockodo.
enum Found {
    /// The entry it changes, `None` if it has to book one again.
    Standing(Option<StoredTimeEntry>),
    /// An earlier try got through unanswered, and left this.
    Landed(Option<StoredTimeEntry>),
}

/// Looks up what the action left, if nobody changed it since.
fn find_live(tracker: &TimeTracker, store: &Mutex<Store>, part: &Part) -> Result<Found, Stop> {
    let Some(after) = &part.after else {
        return Ok(Found::Standing(None));
    };
    match tracker.live(store, after)? {
        Live::There { entry, billed } => {
            let landed = part
                .before
                .as_ref()
                .is_some_and(|wanted| same(wanted, &entry));
            if landed && part.tried.is_some() {
                return Ok(Found::Landed(Some(entry)));
            }
            if !same(after, &entry) {
                return Err(Stop::Refused(Refusal::Changed));
            }
            if billed {
                return Err(Stop::Refused(Refusal::Billed));
            }
            Ok(Found::Standing(Some(entry)))
        }
        Live::Elsewhere { .. } => Err(Stop::Refused(Refusal::Changed)),
        // The try that was not answered deleted it.
        Live::Gone if part.before.is_none() && part.tried.is_some() => Ok(Found::Landed(None)),
        Live::Gone => Err(Stop::Refused(Refusal::Gone)),
    }
}

/// Changes `live` to `entry`, or books `entry` again when there is none.
/// Remembers a try that got no answer.
fn send(
    tracker: &TimeTracker,
    store: &Mutex<Store>,
    part: &mut Part,
    entry: &NewEntry<'_>,
    live: Option<&StoredTimeEntry>,
) -> Result<Created, Stop> {
    if let Some(live) = live {
        let sent = tracker.update(store, live.id, entry, live);
        if matches!(sent, Err(TrackerError::Uncertain(_))) {
            part.tried = Some(Vec::new());
        }
        Ok(sent?.0)
    } else {
        let first = part.tried.is_none();
        let sent = tracker.create_unless_landed(store, entry, &mut part.tried);
        match sent {
            // It was sent, now or before, and has not shown up yet.
            Err(TrackerError::Unreachable(_) | TrackerError::Uncertain(_))
                if part.tried.is_some() =>
            {
                return Err(Stop::Failed(Obstacle::Unconfirmed));
            }
            Err(_) if first => part.tried = None,
            _ => {}
        }
        Ok(sent?.0)
    }
}

impl Part {
    /// Files that Clockodo now has `restored` where this part's action had
    /// left `after`: in the lane, and in the older actions on that entry.
    fn turned(
        &self,
        store: &Mutex<Store>,
        restored: Option<StoredTimeEntry>,
        connection: &Connection<'_>,
    ) -> Result<Self, ApiError> {
        let mut store = lock(store);
        // The lane of another login keeps its own rows.
        if connection.is_current(&store)? {
            match (&restored, &self.after) {
                (Some(entry), _) => store.record_update(entry)?,
                (None, Some(gone)) => store.remove_time_entry(gone.id)?,
                (None, None) => {}
            }
        }
        if let (Some(was), Some(now)) = (&self.before, &restored) {
            for part in store.history().parts_mut::<Self>() {
                for entry in [&mut part.before, &mut part.after].into_iter().flatten() {
                    if entry.id == was.id {
                        if same(entry, was) {
                            entry.clone_from(now);
                        }
                        entry.id = now.id;
                    }
                }
            }
        }
        Ok(Self {
            user: self.user,
            before: self.after.clone(),
            after: restored,
            refuses: None,
            tried: None,
        })
    }
}
