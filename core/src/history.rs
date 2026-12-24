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
}

/// What became of one Undo.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum UndoOutcome {
    Done {
        action: UndoAction,
    },
    /// Dropped: the next Undo reaches the action before it.
    Refused {
        action: UndoAction,
        reason: Refusal,
    },
    /// Kept: the same Undo can be tried again.
    Failed {
        action: UndoAction,
        obstacle: Obstacle,
    },
    /// The action asked for is no longer the newest; nothing was done.
    Stale,
}

/// One action. `held` is what its domain needs to reverse it, or `None` for
/// one that can't be.
pub struct Action {
    id: u32,
    pub domain: Domain,
    kind: ActionKind,
    title: String,
    held: Option<Box<dyn Any + Send>>,
}

impl Action {
    pub fn view(&self) -> UndoAction {
        UndoAction {
            id: self.id,
            kind: self.kind,
            title: self.title.clone(),
            reversible: self.held.is_some(),
        }
    }

    /// What `T`'s domain kept to reverse this action.
    pub fn held<T: 'static>(&self) -> Option<&T> {
        self.held.as_ref()?.downcast_ref()
    }
}

/// The session's actions, oldest first.
#[derive(Default)]
pub struct History {
    past: VecDeque<Action>,
    last_id: u32,
}

impl History {
    /// Adds the newest action. `held` is `None` for one that can't be
    /// reversed: it still takes its place, so that Undo explains it instead
    /// of reaching past it.
    pub fn record<T: Any + Send>(
        &mut self,
        domain: Domain,
        kind: ActionKind,
        title: String,
        held: Option<T>,
    ) {
        self.last_id += 1;
        self.past.push_back(Action {
            id: self.last_id,
            domain,
            kind,
            title,
            held: held.map(|held| Box::new(held) as Box<dyn Any + Send>),
        });
        if self.past.len() > DEPTH {
            self.past.pop_front();
        }
    }

    pub fn state(&self) -> UndoState {
        UndoState {
            undo: self.past.back().map(Action::view),
        }
    }

    /// Marks a point in time, for [`Self::reversible_since`].
    pub fn latest(&self) -> u32 {
        self.last_id
    }

    /// The newest action, if it came after `mark` and can be reversed.
    pub fn reversible_since(&self, mark: u32) -> Option<u32> {
        self.past
            .back()
            .filter(|action| action.id > mark && action.held.is_some())
            .map(|action| action.id)
    }

    /// Takes the newest action out to reverse it, if `id` names it.
    pub fn take(&mut self, id: u32) -> Option<Action> {
        self.past.pop_back_if(|action| action.id == id)
    }

    /// Puts an action that was not reversed back where it was.
    pub fn keep(&mut self, action: Action) {
        self.past.push_back(action);
    }

    /// Every action's own `T`, to follow what has happened to it since.
    pub fn held_mut<T: 'static>(&mut self) -> impl Iterator<Item = &mut T> {
        self.past
            .iter_mut()
            .filter_map(|action| action.held.as_mut()?.downcast_mut())
    }

    /// Forgets the actions whose `T` says so.
    pub fn forget<T: 'static>(&mut self, gone: impl Fn(&T) -> bool) {
        self.past
            .retain(|action| !action.held::<T>().is_some_and(&gone));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded(count: usize) -> History {
        let mut history = History::default();
        for n in 1..=count {
            history.record(Domain::Calendar, ActionKind::Edit, n.to_string(), Some(n));
        }
        history
    }

    #[test]
    fn it_keeps_the_latest_fifty_actions() {
        let mut history = recorded(52);
        let mut titles = Vec::new();
        while let Some(next) = history.state().undo {
            titles.push(next.title);
            history.take(next.id).unwrap();
        }
        assert_eq!(titles.len(), 50);
        assert_eq!(titles[0], "52");
        assert_eq!(titles[49], "3");
    }

    #[test]
    fn only_the_newest_action_can_be_taken() {
        let mut history = recorded(2);
        let newest = history.state().undo.unwrap();
        assert!(history.take(newest.id - 1).is_none());
        assert_eq!(history.state().undo, Some(newest));
    }
}
