// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The one history behind Undo and Redo (ADR 0026): the session's latest
//! actions, newest first. It keeps order, labels and limits only. What an
//! action holds is its domain's own, and only that domain reverses it, so
//! Calendar and Time tracking share this without naming each other
//! (ADR 0024).

use std::{any::Any, collections::VecDeque};

use serde::Serialize;

/// How many actions can be undone.
const DEPTH: usize = 50;

/// The domain that made an action and can reverse it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    Calendar,
    Tracking,
}

/// What the user did, as the UI words it.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionKind {
    Create,
    Edit,
    Delete,
    Move,
    Import,
    Reply,
    DeleteInvitation,
    BookEntry,
    EditEntry,
    DeleteEntry,
    BookAbsence,
}

/// An action as the UI may see it: no earlier value crosses the contract.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoAction {
    pub id: u32,
    pub kind: ActionKind,
    /// The title of what it acted on; empty when it has none.
    pub title: String,
    /// Whether it can be reversed at all. Undo explains one that can't.
    pub reversible: bool,
}

/// The action Undo would reverse and the one Redo would apply again.
#[derive(specta::Type, Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoState {
    pub undo: Option<UndoAction>,
    pub redo: Option<UndoAction>,
}

/// Why an action was dropped instead of reversed.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    /// What it wrote was changed since.
    Changed,
    /// What it acted on no longer exists.
    Gone,
    /// What it deleted is there again.
    AlreadyBack,
    CalendarGone,
    CalendarReadOnly,
    /// Its Calendar became read-only before it was sent.
    NeverReached,
    /// This kind of action can't be taken back.
    Unsupported,
    /// It would change a day before the Time tracker's edit lock.
    EditLocked,
    /// It would book work on a non-working Absence.
    AbsenceBlocks,
    /// The entry spans more than a day.
    MultiDay,
    /// The entry is on a bill already.
    Billed,
    /// The Time tracker is connected as somebody else now.
    OtherLogin,
    /// The Time tracker refused it.
    TrackerRefused,
}

/// Why an action could not be reversed just now.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "why", rename_all = "camelCase")]
pub enum Obstacle {
    CalendarDisabled {
        name: String,
    },
    /// Something is half sent; the next sync settles it.
    Unsettled,
    /// Another Undo or Redo has not finished.
    Running,
    TrackerUnreachable,
    /// The Time tracker asked for a pause.
    TrackerBusy,
    TrackerNeedsLogin,
    /// It was sent, but no answer came: the next try looks first.
    Unconfirmed,
}

/// What became of one Undo or Redo.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum UndoOutcome {
    Done {
        action: UndoAction,
        /// Whether the server may tell attendees.
        notifies: bool,
    },
    /// Only some of its parts were turned. Those `kept` were refused for
    /// good, for `reason` if they share one; those `waiting` can be tried
    /// again.
    Partly {
        action: UndoAction,
        turned: u32,
        kept: u32,
        reason: Option<Refusal>,
        waiting: u32,
        /// Whether the server may tell attendees.
        notifies: bool,
    },
    /// Dropped: the next Undo reaches the action before it.
    Refused { action: UndoAction, reason: Refusal },
    /// Kept: the same Undo can be tried again.
    Failed {
        action: UndoAction,
        obstacle: Obstacle,
    },
    /// The action asked for is no longer the newest; nothing was done.
    Stale,
}

/// How turning an action's parts went, for either domain to add up.
#[derive(Debug, Default)]
pub struct Tally {
    pub turned: usize,
    /// Why the parts refused for good were.
    pub refusals: Vec<Refusal>,
    /// The parts to try again.
    pub waiting: usize,
    /// Why the first of those waits.
    pub obstacle: Option<Obstacle>,
    /// Whether the server may tell attendees.
    pub notifies: bool,
}

impl Tally {
    pub fn outcome(self, action: UndoAction) -> UndoOutcome {
        let notifies = self.notifies;
        let count = |some: usize| u32::try_from(some).unwrap_or(u32::MAX);
        match (self.turned, self.refusals.first(), self.obstacle) {
            (0, None, Some(obstacle)) => UndoOutcome::Failed { action, obstacle },
            // One reason for all of them; several are counted.
            (0, Some(reason), None)
                if self.waiting == 0 && self.refusals.iter().all(|other| other == reason) =>
            {
                UndoOutcome::Refused {
                    action,
                    reason: *reason,
                }
            }
            (_, None, None) if self.waiting == 0 => UndoOutcome::Done { action, notifies },
            // A refused part leaves the action, so it is told now or never.
            _ => UndoOutcome::Partly {
                action,
                turned: count(self.turned),
                kept: count(self.refusals.len()),
                reason: self
                    .refusals
                    .first()
                    .copied()
                    .filter(|one| self.refusals.iter().all(|other| other == one)),
                waiting: count(self.waiting),
                notifies,
            },
        }
    }
}

/// Which way an action is turned: taken back, or applied again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Undo,
    Redo,
}

/// One action. Its parts are what its domain needs to turn it, one for each
/// thing it changed, or `None` for an action that can't be reversed.
pub struct Action {
    id: u32,
    pub domain: Domain,
    kind: ActionKind,
    title: String,
    parts: Option<Box<dyn Any + Send>>,
}

impl Action {
    pub fn view(&self) -> UndoAction {
        UndoAction {
            id: self.id,
            kind: self.kind,
            title: self.title.clone(),
            reversible: self.parts.is_some(),
        }
    }

    /// The parts, as the domain that made them knows them.
    pub fn parts<P: 'static>(&self) -> Option<&Vec<P>> {
        self.parts.as_ref()?.downcast_ref()
    }

    fn parts_mut<P: 'static>(&mut self) -> Option<&mut Vec<P>> {
        self.parts.as_mut()?.downcast_mut()
    }

    fn with<P: Any + Send>(&self, parts: Vec<P>) -> Self {
        Self {
            id: self.id,
            domain: self.domain,
            kind: self.kind,
            title: self.title.clone(),
            parts: Some(Box::new(parts)),
        }
    }
}

/// The session's actions, oldest first, and what the latest Undo reversed.
#[derive(Default)]
pub struct History {
    past: VecDeque<Action>,
    undone: Option<Action>,
    last_id: u32,
    running: Option<Running>,
}

/// The action being turned: it is in neither place until it is filed.
struct Running {
    direction: Direction,
    action: UndoAction,
    /// The newest action when it started. A later one ends Redo.
    latest: u32,
}

impl History {
    /// Adds the newest action. `parts` is `None` for one that can't be
    /// reversed: it still takes its place, so that Undo explains it instead
    /// of reaching past it.
    pub fn record<P: Any + Send>(
        &mut self,
        domain: Domain,
        kind: ActionKind,
        title: String,
        parts: Option<Vec<P>>,
    ) {
        self.undone = None;
        self.last_id += 1;
        self.past.push_back(Action {
            id: self.last_id,
            domain,
            kind,
            title,
            parts: parts.map(|parts| Box::new(parts) as Box<dyn Any + Send>),
        });
        if self.past.len() > DEPTH {
            self.past.pop_front();
        }
    }

    pub fn state(&self) -> UndoState {
        UndoState {
            undo: self
                .past
                .back()
                .map(Action::view)
                .into_iter()
                .chain(self.running(Direction::Undo))
                .max_by_key(|action| action.id),
            redo: self
                .undone
                .as_ref()
                .map(Action::view)
                .or_else(|| self.running(Direction::Redo)),
        }
    }

    fn running(&self, direction: Direction) -> Option<UndoAction> {
        let running = self.running.as_ref()?;
        (running.direction == direction).then(|| running.action.clone())
    }

    /// [`Self::take`] for an action that is turned without the store held:
    /// until [`Self::finish`] no other one starts.
    pub fn start(&mut self, direction: Direction, id: u32) -> Result<Action, UndoOutcome> {
        if let Some(running) = &self.running {
            return Err(UndoOutcome::Failed {
                action: running.action.clone(),
                obstacle: Obstacle::Running,
            });
        }
        let action = self.take(direction, id).ok_or(UndoOutcome::Stale)?;
        self.running = Some(Running {
            direction,
            action: action.view(),
            latest: self.last_id,
        });
        Ok(action)
    }

    /// Ends what [`Self::start`] began.
    pub fn finish(&mut self) {
        self.running = None;
    }

    /// Whether Redo ended while an action was being turned.
    fn overtaken(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|running| running.latest != self.last_id)
    }

    /// Puts an action back in its place, below any made meanwhile.
    fn insert(&mut self, action: Action) {
        let at = self.past.partition_point(|other| other.id < action.id);
        self.past.insert(at, action);
    }

    /// Marks a point in time, for [`Self::reversible_since`].
    pub fn latest(&self) -> u32 {
        self.last_id
    }

    /// The newest action, if it came after `mark` and can be reversed.
    pub fn reversible_since(&self, mark: u32) -> Option<u32> {
        self.past
            .back()
            .filter(|action| action.id > mark && action.parts.is_some())
            .map(|action| action.id)
    }

    /// Takes the action out that `direction` would turn next, if `id` names
    /// it.
    pub fn take(&mut self, direction: Direction, id: u32) -> Option<Action> {
        match direction {
            Direction::Undo => self.past.pop_back_if(|action| action.id == id),
            Direction::Redo => self.undone.take_if(|action| action.id == id),
        }
    }

    /// Puts an action that was not turned back where it was.
    pub fn keep(&mut self, direction: Direction, action: Action) {
        match direction {
            Direction::Undo => self.insert(action),
            Direction::Redo if self.overtaken() => {}
            Direction::Redo => self.undone = Some(action),
        }
    }

    /// Files a turned action: the parts in `left` wait where they were for
    /// another try, and those `turned` can be turned back again, together
    /// with any that were turned before them.
    pub fn turned<P: Any + Send>(
        &mut self,
        direction: Direction,
        action: &Action,
        left: Vec<P>,
        turned: Vec<P>,
    ) {
        let overtaken = self.overtaken();
        if !turned.is_empty() {
            let there = match direction {
                Direction::Undo => self.undone.as_mut(),
                Direction::Redo => self.past.iter_mut().find(|there| there.id == action.id),
            }
            .filter(|there| there.id == action.id)
            .and_then(Action::parts_mut);
            match (there, direction) {
                (Some(parts), _) => parts.extend(turned),
                (None, Direction::Undo) if overtaken => {}
                (None, Direction::Undo) => self.undone = Some(action.with(turned)),
                (None, Direction::Redo) => self.insert(action.with(turned)),
            }
        }
        if !left.is_empty() {
            self.keep(direction, action.with(left));
        }
    }

    /// Every action's own parts, to follow what has happened to them since.
    pub fn parts_mut<P: 'static>(&mut self) -> impl Iterator<Item = &mut P> {
        self.past
            .iter_mut()
            .chain(&mut self.undone)
            .filter_map(Action::parts_mut)
            .flatten()
    }

    /// Forgets the parts `gone` names, and the actions left with none.
    pub fn forget<P: 'static>(&mut self, gone: impl Fn(&P) -> bool) {
        let stays = |action: &mut Action| {
            action.parts_mut().is_none_or(|parts: &mut Vec<P>| {
                parts.retain(|part| !gone(part));
                !parts.is_empty()
            })
        };
        self.past.retain_mut(stays);
        self.undone.take_if(|action| !stays(action));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded(count: usize) -> History {
        let mut history = History::default();
        for n in 1..=count {
            history.record(
                Domain::Calendar,
                ActionKind::Edit,
                n.to_string(),
                Some(vec![n]),
            );
        }
        history
    }

    #[test]
    fn a_refusal_does_not_hide_the_parts_an_error_left_waiting() {
        let tally = Tally {
            refusals: vec![Refusal::Changed],
            waiting: 2,
            ..Tally::default()
        };
        let action = recorded(1).state().undo.unwrap();
        let outcome = tally.outcome(action);
        assert!(
            matches!(
                outcome,
                UndoOutcome::Partly {
                    turned: 0,
                    kept: 1,
                    waiting: 2,
                    ..
                }
            ),
            "{outcome:?}"
        );
    }

    #[test]
    fn it_keeps_the_latest_fifty_actions() {
        let mut history = recorded(52);
        let mut titles = Vec::new();
        while let Some(next) = history.state().undo {
            titles.push(next.title);
            history.take(Direction::Undo, next.id).unwrap();
        }
        assert_eq!(titles.len(), 50);
        assert_eq!(titles[0], "52");
        assert_eq!(titles[49], "3");
    }

    #[test]
    fn one_action_is_turned_at_a_time_and_a_new_one_goes_above_it() {
        let mut history = recorded(2);
        let action = history.start(Direction::Undo, 2).ok().unwrap();
        // It still shows as the next to undo, and says that it is running.
        assert_eq!(history.state().undo.unwrap().id, 2);
        assert!(matches!(
            history.start(Direction::Undo, 1),
            Err(UndoOutcome::Failed {
                obstacle: Obstacle::Running,
                ..
            })
        ));
        history.record(
            Domain::Calendar,
            ActionKind::Edit,
            "newer".into(),
            Some(vec![3]),
        );
        history.turned(Direction::Undo, &action, vec![2], vec![20]);
        history.finish();
        assert_eq!(history.state().redo, None, "a new action ended Redo");
        for id in [3, 2, 1] {
            assert_eq!(history.state().undo.unwrap().id, id);
            history.take(Direction::Undo, id).unwrap();
        }
    }

    #[test]
    fn only_the_newest_action_can_be_taken() {
        let mut history = recorded(2);
        let newest = history.state().undo.unwrap();
        assert!(history.take(Direction::Undo, newest.id - 1).is_none());
        assert_eq!(history.state().undo, Some(newest));
    }

    #[test]
    fn redo_covers_every_part_that_was_reversed_and_ends_with_a_new_action() {
        let mut history = History::default();
        let import = |history: &mut History| {
            history.record(
                Domain::Calendar,
                ActionKind::Import,
                String::new(),
                Some(vec![1, 2, 3]),
            );
        };
        import(&mut history);
        let id = history.latest();
        let action = history.take(Direction::Undo, id).unwrap();
        history.turned(Direction::Undo, &action, vec![2, 3], vec![1]);
        let action = history.take(Direction::Undo, id).unwrap();
        assert_eq!(action.parts::<i32>(), Some(&vec![2, 3]));
        history.turned(Direction::Undo, &action, vec![3], vec![2]);
        let action = history.take(Direction::Redo, id).unwrap();
        assert_eq!(action.parts::<i32>(), Some(&vec![1, 2]));
        history.turned(Direction::Redo, &action, vec![], vec![1, 2]);
        assert_eq!(history.state().redo, None);
        let whole = history.take(Direction::Undo, id).unwrap();
        assert_eq!(whole.parts::<i32>(), Some(&vec![3, 1, 2]));

        history.turned(Direction::Undo, &whole, vec![], vec![3, 1, 2]);
        assert!(history.state().redo.is_some());
        import(&mut history);
        assert_eq!(history.state().redo, None);
    }

    /// One reason says it for all; several would be told as the first.
    #[test]
    fn parts_refused_for_different_reasons_are_counted() {
        let refused = |refusals: &[Refusal]| {
            let tally = Tally {
                refusals: refusals.to_vec(),
                ..Tally::default()
            };
            tally.outcome(UndoAction {
                id: 1,
                kind: ActionKind::Import,
                title: String::new(),
                reversible: true,
            })
        };
        assert!(matches!(
            refused(&[Refusal::Gone, Refusal::Gone]),
            UndoOutcome::Refused {
                reason: Refusal::Gone,
                ..
            }
        ));
        assert!(matches!(
            refused(&[Refusal::Gone, Refusal::Changed]),
            UndoOutcome::Partly {
                turned: 0,
                kept: 2,
                waiting: 0,
                ..
            }
        ));
    }
}
