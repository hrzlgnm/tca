// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! A Pending change's intent (ADR 0005): the user's change in the words
//! they made it, not the finished body. It is versioned JSON in the store,
//! replayed over the local copy by reads and over the server's freshest
//! copy by the push — the same seam logic both ways, so a 412 means replay
//! again, not Conflict.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ical::{
    AttendeeChange, Changes, Edit, EditError, EventClass, EventResource, Kind, Patch,
    RecurrenceChange, SplitError,
};

/// Why an intent could not be replayed over a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayError {
    Edit(EditError),
    Split(SplitError),
    /// The copy is no longer the Event the intent named: its UID changed,
    /// so the href now holds something else (a reused resource path).
    Replaced,
    /// A field an Undo would restore was changed since.
    Clash,
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Edit(err) => write!(f, "{err}"),
            Self::Split(err) => write!(f, "{err}"),
            Self::Replaced => write!(f, "the copy is no longer the Event this change named"),
            Self::Clash => write!(f, "what this change would restore was changed since"),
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

/// How far a Split's truncate has provably got. Persisted before the
/// PUT goes out (Attempted), confirmed only when the PUT answers 2xx
/// (Confirmed), and cleared when every attempt was definitively
/// rejected (None) — an attempt marker alone never proves ownership.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitPhase {
    #[default]
    None,
    Attempted,
    Confirmed,
}

/// What the Undo of a Move expects and restores.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Back {
    /// The Event as the Move wrote it.
    pub expected: String,
    /// The edits made alongside, reversed.
    pub patch: Patch,
}

/// One queued change, as the user made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    /// A locally created Event: its row's bytes, waiting for their first
    /// PUT. The intent is the marker that they still owe the server one,
    /// and carries the intended UID — the one proof a later collision at
    /// the href can be checked against, whatever a pull stored there.
    Create { uid: String, claimed: bool },
    /// An edit replayed onto a copy: a retitle, or a Reply's PARTSTAT.
    Edit(Edit),
    /// The user's delete of the Event the target row holds. `force` is the
    /// user's "delete anyway" after a Conflict with a server-side change.
    /// `base_etag` is the server copy's ETag when the delete was queued:
    /// the baseline the race check compares against, immune to whatever
    /// earlier intents replayed onto the row meanwhile. `None` when the
    /// copy carried no ETag then — an unverifiable baseline, never a
    /// silent match. `await_create` marks a delete queued behind a
    /// claimed local Create: its baseline is the ETag that Create lands
    /// with, reconciled when the delete's turn comes. `theirs` marks a
    /// delete of another organizer's meeting: replay checks the server copy
    /// is still one, never an Event the user organizes.
    Delete {
        force: bool,
        base_etag: Option<String>,
        await_create: bool,
        theirs: bool,
        /// Undo of a create: the Event as it was written. The delete goes
        /// through only while the server's copy still reads the same,
        /// whatever its ETag, because servers rewrite what they are sent.
        expected: Option<String>,
    },
    /// Undo of an edit: each field goes back to its earlier value, while
    /// it still holds what the edit wrote (ADR 0026).
    Restore { uid: String, patch: Patch },
    /// Undo of a Split, or its Redo (`split`): one change with two writes.
    /// While the target Series still reads as `expected`, `patch` gives it its
    /// earlier Occurrences back, and the
    /// new Series, `tail` at `href`, is deleted - or the reverse. What adds
    /// Occurrences goes first: interrupted, some briefly appear twice rather
    /// than go missing.
    Rejoin {
        uid: String,
        expected: String,
        patch: Patch,
        href: String,
        tail: String,
        split: bool,
    },
    /// A Split: the old Series truncated at `at`'s Occurrence, and a new
    /// one under `uid` at `href`, its bytes already the local row's.
    /// `phase` records how far this Split's own truncate got: attempted
    /// (persisted before the PUT, so an uncertain outcome protects the
    /// tail) vs confirmed (the PUT answered 2xx). Only confirmed proves
    /// a missing cut is this Split's doing; a definitively rejected PUT
    /// clears the phase back to none, and an attempt is never promoted
    /// by a matching rule bound alone.
    Split {
        at: String,
        uid: String,
        href: String,
        phase: SplitPhase,
        /// The edit "this and following" carries onto the tail, applied
        /// to its Primary when the tail is composed; `None` for a plain
        /// split with no field changes.
        changes: Option<Changes>,
    },
    /// "This one" deleted: the Primary excludes `recurrence_id`'s
    /// Occurrence and its Override, if any, goes. An ordinary edit push:
    /// replay, then PUT the resource.
    Exclude { recurrence_id: String },
    /// "This and following" deleted: the Series ends just before `at`'s
    /// Occurrence, later Overrides and EXDATEs dropped with it.
    Truncate { at: String },
    /// Moving an Event to another Calendar of the same Account: create
    /// in `calendar_id` at `href`, then delete the source (the change's
    /// own target). `phase` records the create leg like a Split's: once
    /// attempted, the change cannot be discarded back. `base_etag` is
    /// the source copy's ETag when the move was queued, the delete leg's
    /// race baseline; `await_create` marks a source still owing its
    /// first PUT, whose landing settles the baseline.
    Move {
        calendar_id: i64,
        href: String,
        uid: String,
        phase: SplitPhase,
        base_etag: Option<String>,
        await_create: bool,
        /// The edit the move carries, replayed over the freshest source
        /// copy at push time (ADR 0005) before creating in the target.
        changes: Option<Changes>,
        /// Undo of a Move: goes back only while the Event still reads as
        /// the Move left it, and takes back the edits made alongside.
        back: Option<Back>,
    },
}

impl Intent {
    /// Reads the store's spelling of an intent: `kind` names the shape,
    /// the JSON carries the versioned payload. Unreadable means the change can
    /// never apply, so it becomes the user's to discard.
    pub fn from_stored(kind: &str, intent: &Value) -> Option<Self> {
        if !is_readable(kind, intent) {
            return None;
        }
        let text = |name: &str| text_in(intent, name);
        Some(match kind {
            "create" => Self::Create {
                uid: text("uid").unwrap_or_default(),
                claimed: flag_in(intent, "claimed"),
            },
            "retitle" => Self::Edit(Edit::SetSummary(text("summary")?)),
            "edit" => Self::Edit(Edit::Update(changes_in(intent)?)),
            "reply" => Self::Edit(Edit::SetPartstat {
                attendee: text("attendee")?,
                partstat: text("partstat")?,
                recurrence_id: text("recurrence_id").unwrap_or_default(),
                resend: flag_in(intent, "resend"),
                // Absent in payloads written before the UID was carried.
                uid: text("uid").unwrap_or_default(),
            }),
            "delete" => Self::Delete {
                force: flag_in(intent, "force"),
                base_etag: text("etag"),
                await_create: flag_in(intent, "await_create"),
                theirs: flag_in(intent, "theirs"),
                expected: text("expected"),
            },
            "restore" => Self::Restore {
                uid: text("uid")?,
                patch: patch_in(intent)?,
            },
            "rejoin" => Self::rejoin_in(intent, false)?,
            "resplit" => Self::rejoin_in(intent, true)?,
            "override" => Self::Edit(Edit::Occurrence {
                recurrence_id: text("recurrence_id")?,
                changes: changes_in(intent)?,
            }),
            "exclude" => Self::Exclude {
                recurrence_id: text("recurrence_id")?,
            },
            "truncate" => Self::Truncate { at: text("at")? },
            "move" => Self::move_in(intent)?,
            "split" => Self::split_in(intent)?,
            _ => return None,
        })
    }

    /// The Undo of a Split, or its Redo, as [`Self::from_stored`] reads it.
    fn rejoin_in(intent: &Value, split: bool) -> Option<Self> {
        let text = |name: &str| text_in(intent, name);
        Some(Self::Rejoin {
            uid: text("uid")?,
            expected: text("expected")?,
            patch: patch_in(intent)?,
            href: text("href")?,
            tail: text("tail")?,
            split,
        })
    }

    /// A Move, as [`Self::from_stored`] reads it.
    fn move_in(intent: &Value) -> Option<Self> {
        let text = |name: &str| text_in(intent, name);
        Some(Self::Move {
            calendar_id: intent.get("calendar_id").and_then(Value::as_i64)?,
            back: match intent.get("back") {
                None | Some(Value::Null) => None,
                Some(back) => Some(serde_json::from_value(back.clone()).ok()?),
            },
            href: text("href")?,
            uid: text("uid")?,
            changes: carried_changes_in(intent)?,
            phase: phase_in(intent),
            base_etag: text("etag"),
            await_create: flag_in(intent, "await_create"),
        })
    }

    /// A Split, as [`Self::from_stored`] reads it.
    fn split_in(intent: &Value) -> Option<Self> {
        let text = |name: &str| text_in(intent, name);
        Some(Self::Split {
            at: text("at")?,
            uid: text("uid")?,
            href: text("href")?,
            changes: carried_changes_in(intent)?,
            phase: match phase_in(intent) {
                // Payloads written before phases existed: the old
                // boolean could only mean an attempt was recorded.
                SplitPhase::None if flag_in(intent, "truncated") => SplitPhase::Attempted,
                phase => phase,
            },
        })
    }

    /// Writes the store's spelling of an intent: the `kind` text and the
    /// versioned JSON payload. The one place both are spelled, so
    /// queueing and replaying can never drift apart.
    pub fn to_stored(&self) -> (&'static str, Value) {
        match self {
            Self::Create { uid, claimed } => {
                ("create", json!({"v": 1, "uid": uid, "claimed": claimed}))
            }
            Self::Edit(Edit::SetSummary(summary)) => {
                ("retitle", json!({"v": 1, "summary": summary}))
            }
            Self::Edit(Edit::Occurrence {
                recurrence_id,
                changes,
            }) => (
                "override",
                with_changes(json!({"recurrence_id": recurrence_id}), Some(changes)),
            ),
            Self::Edit(Edit::Update(changes)) => ("edit", with_changes(json!({}), Some(changes))),
            Self::Edit(Edit::SetPartstat {
                attendee,
                partstat,
                recurrence_id,
                resend,
                uid,
            }) => {
                let mut payload = json!({"v": 1, "attendee": attendee,
                    "partstat": partstat, "recurrence_id": recurrence_id});
                // Written only when known: an empty UID reads back the same
                // as its absence, so the legacy shape stays for legacy rows.
                if !uid.is_empty() {
                    payload["uid"] = json!(uid);
                }
                // Written only when true: an ordinary answer's payload stays
                // what older readers know, and absence reads as no resend.
                if *resend {
                    payload["resend"] = json!(true);
                }
                ("reply", payload)
            }
            Self::Delete {
                force,
                base_etag,
                await_create,
                theirs,
                expected,
            } => (
                "delete",
                json!({"v": 1, "force": force, "etag": base_etag,
                    "await_create": await_create, "theirs": theirs,
                    "expected": expected}),
            ),
            Self::Restore { uid, patch } => {
                ("restore", json!({"v": 1, "uid": uid, "patch": patch}))
            }
            Self::Rejoin {
                uid,
                expected,
                patch,
                href,
                tail,
                split,
            } => (
                if *split { "resplit" } else { "rejoin" },
                json!({"v": 1, "uid": uid, "expected": expected, "patch": patch, "href": href,
                    "tail": tail}),
            ),
            Self::Exclude { recurrence_id } => {
                ("exclude", json!({"v": 1, "recurrence_id": recurrence_id}))
            }
            Self::Truncate { at } => ("truncate", json!({"v": 1, "at": at})),
            Self::Move {
                calendar_id,
                href,
                uid,
                phase,
                base_etag,
                await_create,
                changes,
                back,
            } => (
                "move",
                with_changes(
                    json!({"calendar_id": calendar_id, "href": href, "uid": uid, "back": back,
                    "etag": base_etag, "await_create": await_create,
                    "phase": match phase {
                        SplitPhase::None => "none",
                        SplitPhase::Attempted => "attempted",
                        SplitPhase::Confirmed => "confirmed",
                    }}),
                    changes.as_ref(),
                ),
            ),
            Self::Split {
                at,
                uid,
                href,
                phase,
                changes,
            } => (
                "split",
                with_changes(
                    json!({"at": at, "uid": uid, "href": href,
                    "phase": match phase {
                        SplitPhase::None => "none",
                        SplitPhase::Attempted => "attempted",
                        SplitPhase::Confirmed => "confirmed",
                    }}),
                    changes.as_ref(),
                ),
            ),
        }
    }

    /// The new Series' href of a Split, or of the Undo of one, borrowed from the stored payload:
    /// the one field the read overlay needs without owning the intent.
    pub fn split_tail_href<'a>(kind: &str, intent: &'a Value) -> Option<&'a str> {
        // Only a readable Split links its tail: an invalid payload
        // (wrong version, missing fields) leaves the change discoverable
        // on its actual target instead of flagging an unrelated row.
        if !matches!(
            Self::from_stored(kind, intent),
            Some(Self::Split { .. } | Self::Rejoin { .. })
        ) {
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

    /// Whose Invitations this asks the server to send again, and the
    /// RECURRENCE-ID of the Occurrence they are for (empty for the Series).
    pub fn resent_invitations(&self) -> Option<(&str, Vec<&str>)> {
        let (recurrence_id, changes) = match self {
            Self::Edit(Edit::Update(changes)) => ("", changes),
            Self::Edit(Edit::Occurrence {
                recurrence_id,
                changes,
            }) => (recurrence_id.as_str(), changes),
            _ => return None,
        };
        let addresses: Vec<_> = changes
            .attendees
            .iter()
            .filter_map(|change| match change {
                AttendeeChange::Resend { address } => Some(address.as_str()),
                _ => None,
            })
            .collect();
        (!addresses.is_empty()).then_some((recurrence_id, addresses))
    }

    /// The field changes of an edit or a Split.
    pub(crate) fn changes(&self) -> Option<&Changes> {
        match self {
            Self::Edit(Edit::Update(changes) | Edit::Occurrence { changes, .. }) => Some(changes),
            Self::Split { changes, .. } => changes.as_ref(),
            _ => None,
        }
    }

    /// Whether this changes the Reminders and nothing else.
    pub(crate) fn only_reminders(&self) -> bool {
        match self {
            Self::Edit(Edit::Update(changes) | Edit::Occurrence { changes, .. }) => {
                changes.only_reminders()
            }
            Self::Restore { patch, .. } => patch.only_reminders(),
            _ => false,
        }
    }

    /// Whether this Reply asks for its REPLY to be delivered again even
    /// though the answer is already stored (RFC 6638 §3.2.7): the one case
    /// a read-back of the same PARTSTAT cannot settle.
    pub fn is_resend(&self) -> bool {
        matches!(self, Self::Edit(Edit::SetPartstat { resend: true, .. }))
    }

    /// Replays the intent over `event`'s copy, for the local view. An
    /// intent that cannot apply leaves the copy as it was: the view falls
    /// back to what stands underneath it.
    pub fn replay_over(&self, event: &mut EventResource) -> Result<(), ReplayError> {
        match self {
            // The row's own bytes are the local view of a created Event;
            // a delete is the row's tombstone. Nothing to replay.
            Self::Create { .. } | Self::Delete { .. } | Self::Move { .. } => Ok(()),
            Self::Edit(edit @ Edit::SetPartstat { uid, .. }) => {
                // The href may have been reused for another Invitation:
                // answering a stranger is worse than dropping the Reply.
                if !uid.is_empty() && event.uid() != uid.as_str() {
                    return Err(ReplayError::Replaced);
                }
                event.try_apply(edit).map_err(ReplayError::Edit)
            }
            Self::Edit(_) | Self::Split { .. } if event.replaced_for(self.changes()) => {
                Err(ReplayError::Replaced)
            }
            Self::Edit(edit) => event.try_apply(edit).map_err(ReplayError::Edit),
            Self::Restore { uid, .. } | Self::Rejoin { uid, .. } if event.uid() != uid => {
                Err(ReplayError::Replaced)
            }
            Self::Restore { patch, .. } | Self::Rejoin { patch, .. } => {
                patch.apply(event).map_err(|_| ReplayError::Clash)
            }
            Self::Exclude { recurrence_id } => event
                .exclude_occurrence(recurrence_id)
                .map_err(ReplayError::Edit),
            Self::Truncate { at } => event.truncate_at(at).map_err(ReplayError::Split),
            Self::Split { at, uid, .. } => {
                // A cut the copy no longer generates must not truncate
                // what stands after it in the local view: validate by
                // composing the tail first, and only truncate for a cut
                // that exists (or one already truncated, which reads
                // back unchanged).
                match event.split_tail(at, uid) {
                    Ok(_) => event.truncate_at(at).map_err(ReplayError::Split),
                    Err(SplitError::CutGone) => {
                        let mut probe = event.clone();
                        match probe.truncate_at(at) {
                            Ok(()) if probe.to_bytes() == event.to_bytes() => Ok(()),
                            _ => Err(ReplayError::Split(SplitError::CutGone)),
                        }
                    }
                    Err(err) => Err(ReplayError::Split(err)),
                }
            }
        }
    }
}

/// Whether the payload has a version this reader knows for its `kind`.
fn is_readable(kind: &str, intent: &Value) -> bool {
    match intent.get("v").and_then(Value::as_i64) {
        Some(1) => true,
        // v2 to v8 only ever mark Changes (see `with_changes`).
        Some(2..=8) => matches!(kind, "edit" | "override" | "move" | "split"),
        _ => false,
    }
}

/// A text field of a stored intent.
fn text_in(intent: &Value, name: &str) -> Option<String> {
    intent.get(name).and_then(Value::as_str).map(str::to_owned)
}

/// A marker of a stored intent, off when it is not written.
fn flag_in(intent: &Value, name: &str) -> bool {
    intent.get(name).and_then(Value::as_bool).unwrap_or(false)
}

/// The fields the Undo of a stored edit or Split puts back.
fn patch_in(intent: &Value) -> Option<Patch> {
    serde_json::from_value(intent.get("patch")?.clone()).ok()
}

/// How far the first write of a stored Split or Move got.
fn phase_in(intent: &Value) -> SplitPhase {
    match intent.get("phase").and_then(Value::as_str) {
        Some("attempted") => SplitPhase::Attempted,
        Some("confirmed") => SplitPhase::Confirmed,
        _ => SplitPhase::None,
    }
}

/// The edit a stored Split or Move carries: `None` when it is unreadable,
/// `Some(None)` when there is none.
fn carried_changes_in(intent: &Value) -> Option<Option<Changes>> {
    let changes = changes_in(intent)?;
    Some((changes != Changes::default()).then_some(changes))
}

/// Reads the [`Changes`] fields of a stored payload; absent ones stay `None`.
/// Attendees or an organizer that don't read make the whole payload unreadable: dropping them
/// would push the rest as if nobody had been invited.
fn changes_in(intent: &Value) -> Option<Changes> {
    let instant = |name: &str| intent.get(name).and_then(Value::as_i64);
    Some(Changes {
        summary: intent
            .get("summary")
            .and_then(Value::as_str)
            .map(str::to_owned),
        location: intent
            .get("location")
            .and_then(Value::as_str)
            .map(str::to_owned),
        description: intent
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned),
        categories: intent
            .get("categories")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| value.as_str().map(str::to_owned))
                    .collect()
            }),
        class: intent
            .get("class")
            .and_then(Value::as_str)
            .map(EventClass::parse),
        // Stored with its serde spelling ("busy"/"free"), not the iCalendar
        // OPAQUE/TRANSPARENT.
        transparency: intent
            .get("transparency")
            .and_then(Value::as_str)
            .and_then(|value| serde_json::from_value(json!(value)).ok()),
        times: instant("start").zip(instant("end")),
        reminders: intent
            .get("reminders")
            .and_then(Value::as_array)
            .map(|values| values.iter().filter_map(Value::as_i64).collect()),
        all_day: intent
            .get("all_day")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        kind: match intent.get("kind").and_then(Value::as_str) {
            Some("all_day") => Some(Kind::AllDay),
            Some(zone) => zone
                .strip_prefix("timed:")
                .map(|zone| Kind::Timed(zone.to_owned())),
            None => None,
        },
        recurrence: intent
            .get("recurrence")
            .and_then(|value| serde_json::from_value::<RecurrenceChange>(value.clone()).ok()),
        organizer: match intent.get("organizer") {
            Some(organizer) => Some(organizer.as_str()?.to_owned()),
            None => None,
        },
        attendees: match intent.get("attendees") {
            Some(attendees) => serde_json::from_value(attendees.clone()).ok()?,
            None => vec![],
        },
        event_uid: intent
            .get("event_uid")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// Adds `changes` and the payload version to `payload`. Version 2 marks
/// Changes an older reader would misapply: All-day endpoints given as
/// instants, or a switch of kind. Version 3 adds a description, which a
/// v2 reader accepts but silently drops. Version 4 adds Categories, which
/// a v3 reader would silently drop too. Version 5 adds the Event class,
/// which a v4 reader would drop the same way. Version 6 adds the repeat
/// rule, which a v5 reader would drop too, version 7 the organizer and
/// attendee edits, and version 8 whether the Event blocks the user's time.
fn with_changes(mut payload: Value, changes: Option<&Changes>) -> Value {
    let mut version = 1;
    if let Some(changes) = changes {
        if let Some(summary) = &changes.summary {
            payload["summary"] = json!(summary);
        }
        if let Some(location) = &changes.location {
            payload["location"] = json!(location);
        }
        if let Some(description) = &changes.description {
            payload["description"] = json!(description);
            version = 3;
        }
        if let Some(categories) = &changes.categories {
            payload["categories"] = json!(categories);
            version = 4;
        }
        if let Some(class) = changes.class {
            payload["class"] = json!(class);
            version = 5;
        }
        if let Some(transparency) = changes.transparency {
            payload["transparency"] = json!(transparency);
            version = 8;
        }
        if let Some((start, end)) = changes.times {
            payload["start"] = json!(start);
            payload["end"] = json!(end);
            if changes.all_day {
                payload["all_day"] = json!(true);
                version = version.max(2);
            }
        }
        if let Some(reminders) = &changes.reminders {
            payload["reminders"] = json!(reminders);
        }
        if let Some(kind) = &changes.kind {
            payload["kind"] = json!(match kind {
                Kind::AllDay => "all_day".to_owned(),
                Kind::Timed(zone) => format!("timed:{zone}"),
            });
            version = version.max(2);
        }
        if let Some(recurrence) = &changes.recurrence {
            payload["recurrence"] = json!(recurrence);
            version = version.max(6);
        }
        if let Some(organizer) = &changes.organizer {
            payload["organizer"] = json!(organizer);
            version = version.max(7);
        }
        if !changes.attendees.is_empty() {
            payload["attendees"] = json!(changes.attendees);
            version = version.max(7);
        }
        if let Some(uid) = &changes.event_uid {
            payload["event_uid"] = json!(uid);
        }
    }
    payload["v"] = json!(version);
    payload
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn replay_errors_describe_every_variant_and_convert_from_editing() {
        let errors = [
            ReplayError::from(EditError::NotTimed),
            ReplayError::from(SplitError::BadCut),
            ReplayError::Replaced,
            ReplayError::Clash,
        ];
        for error in errors {
            assert!(!error.to_string().is_empty());
        }
        assert_eq!(
            Intent::from_stored("unknown", &serde_json::json!({"v": 1})),
            None
        );
        assert_eq!(
            Intent::from_stored("create", &serde_json::json!({"v": 999})),
            None
        );
    }
}
