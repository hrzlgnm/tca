# The core owns Reminder planning and delivery policy

Reminders were resolved in the core but planned in the shell (`src-tauri/src/reminders.rs`): the loop, the delivery window, the retry-once record, the settle-before-show ordering and the summary batching all lived beside Tauri, so only their pure helpers could be tested. That is presentation-adjacent policy in the wrong layer (ADR 0001): the core is the only place that knows the store, the Pending overlay and the Reminder records.

The core `reminders` module now owns it:

- `Planner::plan(now)` returns what to show (single notifications and summaries), the Reminders each covers, and `next_wake`. The shell sleeps for `next_wake` capped at its 15 s constant, shows each notification and reports `shown(id)` or `failed(id)` back.
- The planner settles a Reminder before it asks for it to be shown, and keeps the settle receipt until the shell reports. A failed show undoes the receipt, so the Reminder is planned again; if the undo itself fails it is logged and the Reminder stays recorded as shown. A failure already retried is not retried a second time, so a dead notification server cannot grow the window.
- Eligibility (a Calendar gone, disabled or removed since the snapshot; a policy that no longer plans the trigger) is re-checked inside the planner under the lock it settles with. Hidden is view-only and still reminds (ADR 0007).
- The delivery window arithmetic is in the core. The 15 s wake cap stays a shell constant: it is the safety net for syncs, clock jumps, resumes and zone changes, not part of the policy.
- Before it reads, a plan builds what the projection is missing, in slices that release the store between them. A large pull would otherwise leave every plan to the canonical expansion of the whole store, and Reminders due meanwhile late.
- A projection read error is logged and falls back to the canonical expansion, never silently collapsed into a cold projection (ADR 0015).

## Consequences

- A plan is testable without Tauri, with a fake notifier reporting the outcomes; the Tauri shell keeps only notification dispatch, action handling, the summary lists kept for taps and the startup gate.
- The shell no longer re-implements settle-before-show or retry-once.
- The store is taken by the planner only for its short reads and settles, never across the Event expansion or the look-ahead.
