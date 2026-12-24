# Undo design

The V2 design for Undo and Redo, resolving [#219](https://github.com/hrzlgnm/tca/issues/219). Nothing here is implemented yet. The lasting architectural choice is in [ADR 0026](../adr/0026-undo-is-a-guarded-reversing-change.md); terms are from the [glossary](../../GLOSSARY.md).

## In short

- Undo reverses your latest action, whether or not it has synced. It never waits for, or races, a push.
- It restores only what the action touched, and never replaces a newer value.
- Events and Time entries share one history: the latest 50 actions since tca started.
- One press does one thing. An action that can't be undone is explained, not skipped.

## Interaction

### History

- **Order:** strictly newest first. There is no way to undo an older action on its own.
- **Depth and lifetime:** 50 actions, in memory. Quitting tca clears it. An Undo already made is an ordinary Pending change and still syncs after a restart.
- **What counts as one action:** one thing the user did. An `.ics` import is one action. So is saving a Time entry together with deleting the entries it covers.
- **What enters it:** successful actions on Events and Time entries, plus the actions marked "says it can't" below. A refused action, or a save that changed nothing, does not enter.
- **What leaves it:** an action whose change the user discards from a Conflict never took effect, so it is removed.

### Redo

Redo applies again the action the latest Undo reversed. Only that one: after three Undos, Redo brings back the third. Any new action clears it. After a partly done Undo, it covers the parts that were reversed. Redo follows the same guards as Undo, and the redone action becomes the newest in the history again.

### Controls

| Control | Behaviour |
|---|---|
| **Undo** button on the success toast | Undoes that toast's action. If a newer action exists by then, it does nothing and says so. |
| **Ctrl+Z** / **Ctrl+Shift+Z** | Undo / Redo. Inside a text field, and while a dialog is open, they keep their normal meaning. |
| Command palette | Names the action: "Undo delete 'Standup'", "Redo move 'Review'". Shows the shortcut. Absent when there is nothing to undo. |

The palette keeps Undo findable after the toast is gone. There is no history panel.

The toast button is reachable by keyboard, and the toast's timer pauses while it is focused or hovered. Every result is announced through a polite live region, and refusals through an assertive one. Focus stays where it was, or moves to the week grid if the focused card disappeared.

### Outcomes

| Outcome | Example wording | What happens to the action |
|---|---|---|
| **Done** | "Undid delete 'Standup'" | Moves to Redo |
| **Done, attendees affected** | "Undid move 'Review'. Attendees may be notified again." | Moves to Redo |
| **Partly done** | "Removed 10 of 12 imported Events. 2 were changed since and were kept." | Parts that failed for now stay for another try; parts refused for good are dropped |
| **Refused for good** | "Can't undo edit 'Review': it was changed elsewhere since." | Dropped, so the next press reaches the action before it |
| **Failed for now** | "Couldn't undo: Clockodo can't be reached." | Kept |
| **Unknown** | "Couldn't confirm the Undo with Clockodo." | Kept; Clockodo is checked before anything is sent again |

"Done" for an Event means the same as for any edit: applied in tca and queued for the server. The existing Pending change status shows whether it has synced.

## What can be undone

### Events

The core compares the current value with what the action wrote. "Unchanged" below ignores fields the server or the scheduling rules maintain, such as timestamps, `SEQUENCE` and delivery status. Times, zone, all-day state and the repeat rule count as one field, because restoring only some of them could produce an Event nobody made.

| Action | Undo | Refused when |
|---|---|---|
| Create | Deletes the Event | It was changed since |
| Import | Deletes each imported Event | Judged per Event |
| Edit, drag or resize (one-off, or scope "all") | Restores the fields the action changed | One of those fields was changed since, or the Event is gone |
| Edit, scope "this one" | Restores the earlier Override, or removes the new one | That Override was changed since |
| Edit, scope "this and following" (a Split) | Removes the new Series and extends the old one again | Either Series was changed since |
| Move to another Calendar, with any edits made alongside | Moves the Event back and restores the edits | The Event was changed since, or the original Calendar is gone, disabled or read-only |
| Delete (one-off, or scope "all") | Restores the whole Event | The Event is already back, or its Calendar is gone, disabled or read-only |
| Delete, scope "this one" | Restores the Occurrence and its Override | The Occurrence is no longer excluded |
| Delete, scope "this and following" | Extends the Series and restores its Overrides | The Series' end was changed since |

In a multi-field edit, one clashing field refuses the whole Undo, so the user never gets half of an old state.

Meetings the user organizes follow the same table. The server may notify attendees again, and the result says so.

### Replies, Invitations and Time entries

| Action | Undo | Limits |
|---|---|---|
| Reply | Says it can't | The organizer may already have been told, and tca can't restore "no reply yet". The message suggests replying again. |
| Delete an Invitation | Says it can't | The organizer may already have been told the user declined |
| Resend an Invitation, retry a Reply | Not in the history | They repeat a delivery and change nothing |
| Book a Time entry | Deletes it | Refused if it was changed since |
| Edit a Time entry | Restores the earlier values | Refused if it was changed since |
| Delete a Time entry | Books it again with the same values, under a new id | Clockodo may refuse it |
| Book an Absence | Says it can't | tca has no way to delete an Absence |

Clockodo's own rules still apply to Time entry reversals. The edit lock, a blocking Absence, the single-day rule, or an entry already billed refuses the Undo for good.

If a booking, edit or deletion ends with an unknown result, it enters the history as "says it can't". Otherwise Ctrl+Z would skip it and reverse something older.

### Never in the history

Calendar settings, colours and visibility, customer colours, Reminder snooze and dismiss, and removing an Account, Subscription or Calendar. Ctrl+Z passes over these.

## Behaviour in each sync state

| State of the original | What Undo does | What the user sees |
|---|---|---|
| **Never attempted** | Withdraws it, or queues a reversal behind it | The old state, at once |
| **Being sent** | Queues a reversal behind it | The old state, at once |
| **Attempted, result unknown** | Queues a reversal behind it. The original settles against the server's copy first. | The old state, at once |
| **Accepted** | Queues a reversal, guarded by the values the action wrote | The old state, at once, or a refusal if a sync already brought in a newer value |
| **In Conflict** | Discards it | The server's version. If it can't be discarded yet (a half-finished Split), Undo fails for now. |
| **Reverted** (the Calendar became read-only) | Nothing to reverse; the action is dropped | A message saying the change never reached the server |

- **The original ends in Conflict while its reversal waits behind it:** if nothing of the original reached the server, both are dropped. The user already asked for it to be gone. Otherwise the Conflict stands and the reversal waits.
- **The reversal finds a newer value at push time:** it becomes a Conflict, handled like any other. Discarding it keeps the server's version. Applying it again checks the guard again, so it can never overwrite the newer value by accident.
- **The reversal's own push has an unknown result:** it is replayed on a fresh copy. If the field already holds the restored value, the reversal has landed and is finished. This makes replay safe to repeat.
- **Offline:** Event Undo works and queues. Time entry Undo fails for now and stays in the history.
- **Restart:** the history and Redo are gone. Queued reversals carry their own guard values, so they continue without the history.

"Never attempted" is stricter than today's discard, which allows dropping a plain edit after a lost answer or a crash. Withdrawal needs no claim, no recorded attempt, no unclear earlier result, and no later change that builds on this one. It must check and remove under the same store lock. In any doubt, the core queues a reversal.

## Fit with the architecture

### Where history lives

In the core's memory, not the store and not the UI.

- **Not the UI:** the values needed to reverse an Event are raw iCalendar data, which ADR 0007 keeps inside the core.
- **Not the store:** history is meant to end with the session, so saving it would add a schema and a cleanup rule for no user benefit. The store does keep queued reversals, as it keeps every Pending change (ADR 0002, 0006).

The history module only keeps order, labels and limits. It is shared infrastructure alongside `store` and `api`. Calendar and Time tracking each capture and reverse their own actions, and the app shell sends an Undo to the domain that owns it, so neither imports the other (ADR 0024).

Rules the module must keep:

1. An action is recorded by the same core operation that applies it, never by a second call from the UI.
2. Undo and Redo run one at a time. While a Time entry Undo waits for Clockodo, another press reports that Undo is still running.
3. A restored item keeps its place in the history. Restoring gives an Event a new address and a Time entry a new id, and older actions on that item must follow it. Otherwise "edit, delete, Undo, Undo" would fail at the second Undo.
4. Captured Event and Time entry contents are never logged (ADR 0025).

### New Pending intents

ADR 0005's queue and replay stay as they are. Reversals add intents that carry a guard:

- **Restore values:** expected and earlier value per field, for one-off Events, Series and Overrides. It also covers bringing back an excluded Occurrence or a shortened Series.
- **Restore an Event:** the saved Event, created under its old UID at a new address.
- **Guarded delete:** for reversing a create. It compares the Event's contents, not its ETag, because servers rewrite what tca sends.
- **Rejoin a Split:** one change with two server writes. It checks both Series, extends the old one, then deletes the new one. If interrupted, Occurrences briefly appear twice rather than go missing.
- **Move back:** the existing move with a guard and the earlier values.

### Core and UI contract

Names are proposals; the shapes matter.

- `getUndoState()` returns the action Undo would reverse and the one Redo would apply. Each has an opaque id, a kind, a title and whether it can be reversed. No earlier values cross the seam.
- `undo(actionId)` and `redo(actionId)` return one of the outcomes above, with the `MutationResult` where Events changed. The id must be the newest action, so a stale toast can't reverse something else.
- `undoStateChanged` tells the UI to read the state again.
- Refusals are outcomes, not errors, because the UI must say what happened to the action. `ApiError` (ADR 0022) stays for real failures.
- Saving a Time entry and deleting the entries it covers becomes one core command. Today the UI runs those deletions one by one, so the core can't tell that they belong together.

## Restoring deleted Events on real servers

Undoing a deletion depends on servers accepting a deleted UID again. Checked on 2026-12-24 with a Series that had an Override and an excluded Occurrence, and no attendees:

| Server | How | Result |
|---|---|---|
| Nextcloud 35.0.4 | Run against a throwaway local container | Restored under the same UID at a new address, byte for byte. Delete, restore, delete, restore worked. A second live Event with the same UID was refused with 409. |
| SOGo (source at `9e2adee`) | Read, not run | Refuses a UID only while a live Event in the Calendar uses it, so a restore should work |

A 409 on restore therefore means the Event is already back, and the restore becomes a Conflict. tca keeps its rule of never reusing an address.

**Still to verify during implementation:** a restore on a running SOGo server, and restoring a Meeting on either server.

## Details proposed while writing

These follow from the agreed model but were not discussed one by one. Review them in particular:

- One clashing field refuses the whole Undo of an edit.
- Times, zone, all-day state and repeat rule are restored together.
- A Time entry write with an unknown result blocks Ctrl+Z once instead of being skipped.
- A restored Meeting gets a higher `SEQUENCE` than its cancellation, and its attendees are asked to reply again, because the cancellation ended their earlier Replies.
- Ctrl+Z does nothing to the calendar while a dialog is open.

## Test plan

Tests assert what the user sees and what the server ends up with, never the shape of the history.

### Week view (`src/week/WeekView.test.ts`)

- The toast button, Ctrl+Z and the palette each undo the latest action; the palette names it.
- Ctrl+Z in a text field or with a dialog open leaves the calendar alone.
- An Event edit followed by a Time entry edit is undone in that reverse order.
- Each outcome shows its message, is announced, and leaves the next press on the right action.
- After a Reply, the first press explains and the second undoes the action before it.
- A stale toast button does not undo a newer action.
- Redo brings back the latest Undo only, and a new action clears it.
- The toast's timer pauses while its button has focus, and focus survives a card disappearing.

### Core changes and sync (`core/tests/pending.rs`, `core/tests/replay.rs`)

- Every Event row of the matrix, undone and redone, before a push and after acceptance: the final server copy equals the original in every user-visible field.
- Undo while the original's push is in flight: both land in order.
- Undo after a push whose answer was lost, both when the write landed and when it did not.
- A remote change to another field survives Undo; a remote change to the same field refuses it, or becomes a Conflict if only the push finds it.
- An original that ends in Conflict without landing takes its reversal with it.
- A half-finished Split, and a rejoin interrupted between its two writes, lose no Occurrence.
- A queued reversal still lands after the store is reopened.
- Edit, delete, Undo, Undo restores the Event as it was before the edit.
- An import with one Event changed since removes the others and reports the one it kept.
- Withdrawal never happens once an attempt is recorded.

### Time entries (`core/tests/tracking.rs`)

- Booking, editing and deleting are each reversed, and a rebooked entry's new id is followed by older actions.
- A lost answer is checked before anything is sent again, and never books twice.
- The edit lock, a blocking Absence and a changed entry refuse the Undo; no network keeps it.
- A save with covered entries is one Undo, including when only some entries come back.

### Boundaries and servers

- `core/tests/domain_boundary.rs` accepts history as shared and still fails if either domain imports the other.
- The Radicale rig covers restore under the same UID. A Meeting restore is checked by hand on Nextcloud and SOGo.

## Implementation slices

To be filed as issues once this design is accepted. Each is usable on its own.

1. **Undo for simple Events:** the history, the contract, the controls, and create, edit and delete for one-off Events. Actions not yet supported say they can't be undone.
2. **Redo.**
3. **Series scopes:** Overrides, excluded Occurrences, shortened Series and Splits.
4. **Moves between Calendars and imports.**
5. **Meetings:** the notice, the restore rules and the check on real servers.
6. **Time entries:** booking, editing, deleting, and the combined save.

Slice 1 comes first. The others build on it and can be done in any order.
