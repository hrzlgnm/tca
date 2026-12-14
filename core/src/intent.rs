// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! A Pending change's intent (ADR 0005): the user's change in the words
//! they made it, not the finished body. It is versioned JSON in the store,
//! replayed over the local copy by reads and over the server's freshest
//! copy by the push — the same seam logic both ways, so a 412 means replay
//! again, not Conflict.

use serde_json::{Value, json};

use crate::ical::{Edit, EditError, EventResource, SplitError};

/// Why an intent could not be replayed over a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayError {
    Edit(EditError),
    Split(SplitError),
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Edit(err) => write!(f, "{err}"),
            Self::Split(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ReplayError {}

impl From<EditError> for ReplayError {
    fn from(err: EditError) -> Self {
        Self::Edit(err)
    }
}

impl From<SplitError> for ReplayError {
    fn from(err: SplitError) -> Self {
        Self::Split(err)
    }
}

/// One queued change, as the user made it. The store's `kind` text and the
/// versioned `v1` JSON payload spell the same thing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    /// A locally created Event: its row's bytes, waiting for their first
    /// PUT. The intent is the marker that they still owe the server one.
    Create,
    /// An edit replayed onto a copy: a retitle, or a Reply's PARTSTAT.
    Edit(Edit),
    /// The user's delete of the Event the target row holds. `force` is the
    /// user's "delete anyway" after a Conflict with a server-side change.
    Delete { force: bool },
    /// A Split: the old Series truncated at `at`'s Occurrence, and a new
    /// one under `uid` at `href`, its bytes already the local row's.
    Split {
        at: String,
        uid: String,
        href: String,
    },
}

impl Intent {
    /// Reads the store's spelling of an intent: `kind` names the shape,
    /// the JSON carries the `v1` payload. Unreadable means the change can
    /// never apply, so it becomes the user's to discard.
    pub fn from_stored(kind: &str, intent: &Value) -> Option<Self> {
        if intent.get("v").and_then(Value::as_i64) != Some(1) {
            return None;
        }
        let text = |name: &str| intent.get(name).and_then(Value::as_str).map(str::to_owned);
        Some(match kind {
            "create" => Self::Create,
            "retitle" => Self::Edit(Edit::SetSummary(text("summary")?)),
            "reply" => Self::Edit(Edit::SetPartstat {
                attendee: text("attendee")?,
                partstat: text("partstat")?,
            }),
            "delete" => Self::Delete {
                force: intent
                    .get("force")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            "split" => Self::Split {
                at: text("at")?,
                uid: text("uid")?,
                href: text("href")?,
            },
            _ => return None,
        })
    }

    /// Writes the store's spelling of an intent: the `kind` text and the
    /// versioned `v1` JSON payload. The one place both are spelled, so
    /// queueing and replaying can never drift apart.
    pub fn to_stored(&self) -> (&'static str, Value) {
        match self {
            Self::Create => ("create", json!({"v": 1})),
            Self::Edit(Edit::SetSummary(summary)) => {
                ("retitle", json!({"v": 1, "summary": summary}))
            }
            Self::Edit(Edit::SetPartstat { attendee, partstat }) => (
                "reply",
                json!({"v": 1, "attendee": attendee, "partstat": partstat}),
            ),
            Self::Delete { force } => ("delete", json!({"v": 1, "force": force})),
            Self::Split { at, uid, href } => {
                ("split", json!({"v": 1, "at": at, "uid": uid, "href": href}))
            }
        }
    }

    /// A Split intent's new Series href, borrowed from the stored payload:
    /// the one field the read overlay needs without owning the intent.
    pub fn split_tail_href<'a>(kind: &str, intent: &'a Value) -> Option<&'a str> {
        if kind != "split" {
            return None;
        }
        intent.get("href").and_then(Value::as_str)
    }

    /// Whether this is a Reply — the one intent a gone Invitation drops
    /// silently instead of Conflicting: a cancelled or deleted Invitation
    /// needs no answer.
    pub fn is_reply(&self) -> bool {
        matches!(self, Self::Edit(Edit::SetPartstat { .. }))
    }

    /// Replays the intent over `event`'s copy, for the local view. An
    /// intent that cannot apply leaves the copy as it was: the view falls
    /// back to what stands underneath it.
    pub fn replay_over(&self, event: &mut EventResource) -> Result<(), ReplayError> {
        match self {
            // The row's own bytes are the local view of a created Event;
            // a delete is the row's tombstone. Nothing to replay.
            Self::Create | Self::Delete { .. } => Ok(()),
            Self::Edit(edit) => event.try_apply(edit).map_err(ReplayError::Edit),
            Self::Split { at, .. } => event.truncate_at(at).map_err(ReplayError::Split),
        }
    }
}
