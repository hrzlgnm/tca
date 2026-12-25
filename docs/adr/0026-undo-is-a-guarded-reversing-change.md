# Undo is a guarded reversing change

V1's Undo withdrew a Pending change before its first push. Background sync pushes within milliseconds, so that only worked with a hold on every push, an in-flight guard and crash evidence, and it still ended after seconds. V1 removed it ([#216](https://github.com/hrzlgnm/tca/issues/216)).

Undo is now **a new change that reverses the user's action**. It works the same before, during and after sync:

- **No hold.** Pushes are never delayed for Undo. The original may be visible to other clients until the reversal arrives.
- **Calendar reversals are Pending intents** (ADR 0005). They apply locally at once, queue behind the change they reverse, work offline and survive a restart. Withdrawing a change that was never attempted is an optimisation inside the core, with the same visible result.
- **Reversals are guarded.** A reversal carries the values the action wrote and the values it replaced on the server, which are saved before each write is sent because the server may hold a newer value than tca showed. It restores a field only while that field still holds what the action wrote. This is the one exception to ADR 0005's rule that tca's replay wins silently: an edit says what the user wants now, while Undo restores an old value and must not overwrite a newer one. A clash found locally is refused; one found at push time becomes a Conflict.
- **Undoing a Split is one change with two writes, and the write that adds Occurrences goes first.** Undo extends the old Series before it deletes the new one, and Redo creates the new Series before it truncates the old one. ADR 0005 has a Split truncate first, so that it never duplicates an Occurrence. A reversal prefers a short duplicate to a gap, because it holds the only copy of what it brings back. Both Series are checked before either is written.
- **Time entry reversals call Clockodo directly**, as every Time entry write does, and report success only once Clockodo confirms.
- **One history, in the core's memory.** It holds the latest 50 actions across Events and Time entries, newest first, and ends with the session. It is shared infrastructure in the sense of ADR 0024: it orders opaque actions, each domain reverses its own, and the app shell dispatches between them.

## Considered options

- **Withdraw only, with a hold** (V1): nothing leaks to other clients, but every edit is delayed and Undo expires after seconds.
- **Withdraw if unsent, otherwise reverse, as two visible behaviours**: two sets of rules for one button.
- **Unguarded reversal**: simpler, but silently destroys a newer change the user may never have seen.
- **History in the store**: survives a restart, but Ctrl+Z could then reverse something from days ago, and deleted Events would stay in the database.
- **One history per domain**: follows the code split, but makes Ctrl+Z depend on focus. Users remember what they did last, not which system owns it.

## Consequences

- The store keeps no earlier version of an Event, so the core must capture the replaced values, or the whole Event for a deletion, when the action is applied, and correct them from the server's copy when it is pushed.
- A restored Event keeps its UID but gets a new address on the server, and a restored Time entry gets a new id. Older actions in the history must follow the restored item.
- Replies, Absence bookings and deleted Invitations cannot be undone. Ctrl+Z says so instead of skipping to an older action.
- Decision: [Design a dependable Undo system for V2](https://github.com/hrzlgnm/tca/issues/219).

Spec: [Undo and Redo](https://github.com/hrzlgnm/tca/issues/677), with the behaviour, action matrix, contract and test plan.
